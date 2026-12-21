using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Threading.Tasks;

public static class WindowsLauncher
{
    const string Application = "rusty-plumber.exe";

    static string Digest(Stream input)
    {
        using (var sha = SHA256.Create())
            return BitConverter.ToString(sha.ComputeHash(input)).Replace("-", "");
    }

    static string RelativeName(string name)
    {
        name = name.Replace('\\', '/');
        foreach (string part in name.Split('/'))
            if (part.Length == 0 || part == "." || part.EndsWith(".") || part.EndsWith(" ") ||
                part.Contains(":") || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                throw new InvalidDataException("Invalid package path.");
        return name;
    }

    static bool IsLink(FileSystemInfo item)
    {
        return (item.Attributes & FileAttributes.ReparsePoint) != 0;
    }

    static bool Matches(string root, Dictionary<string, string> files)
    {
        var pending = new Stack<DirectoryInfo>();
        pending.Push(new DirectoryInfo(root));
        int count = 0;
        while (pending.Count > 0)
        {
            var folder = pending.Pop();
            if (IsLink(folder))
                return false;
            foreach (var item in folder.EnumerateFileSystemInfos())
            {
                if (IsLink(item))
                    return false;
                if (item is DirectoryInfo)
                {
                    pending.Push((DirectoryInfo)item);
                    continue;
                }
                string hash;
                string name = item.FullName.Substring(root.Length + 1).Replace('\\', '/');
                if (!files.TryGetValue(name, out hash))
                    return false;
                using (var input = File.OpenRead(item.FullName))
                    if (Digest(input) != hash)
                        return false;
                count++;
            }
        }
        return count == files.Count;
    }

    static FileStream LockPackage(string path)
    {
        var timer = Stopwatch.StartNew();
        for (;;)
        {
            try { return File.Open(path, FileMode.OpenOrCreate, FileAccess.ReadWrite, FileShare.None); }
            catch (IOException e)
            {
                int code = e.HResult & 0xffff;
                if ((code != 32 && code != 33) || timer.ElapsedMilliseconds >= 60000)
                    throw;
                Thread.Sleep(100);
            }
        }
    }

    public static string Prepare(string cache, Stream manifest, Stream payload)
    {
        string key = Digest(manifest);
        manifest.Position = 0;
        var files = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        using (var reader = new StreamReader(manifest))
        {
            string line;
            while ((line = reader.ReadLine()) != null)
            {
                if (line.Length < 66 || line[64] != ' ')
                    throw new InvalidDataException("Invalid package manifest.");
                files.Add(RelativeName(line.Substring(65)), line.Substring(0, 64));
            }
        }
        if (!files.ContainsKey(Application))
            throw new InvalidDataException("Missing application.");
        var parent = Directory.CreateDirectory(cache);
        if (IsLink(parent))
            throw new IOException("Unexpected cache link.");
        var root = Path.Combine(parent.FullName, key);
        using (LockPackage(root + ".lock"))
        {
            if (Directory.Exists(root) && Matches(root, files))
                return root;
            string stage = Path.Combine(parent.FullName, Guid.NewGuid().ToString("N") + ".tmp");
            Directory.CreateDirectory(stage);
            try
            {
                using (var archive = new ZipArchive(payload, ZipArchiveMode.Read, true))
                    foreach (var entry in archive.Entries)
                    {
                        if (entry.FullName.EndsWith("/") || entry.FullName.EndsWith("\\"))
                            continue;
                        string name = RelativeName(entry.FullName);
                        if (!files.ContainsKey(name))
                            throw new InvalidDataException("Unexpected package entry.");
                        string path = Path.Combine(stage, name);
                        Directory.CreateDirectory(Path.GetDirectoryName(path));
                        using (var input = entry.Open())
                        using (var output = File.Open(path, FileMode.CreateNew, FileAccess.Write))
                            input.CopyTo(output);
                    }
                if (!Matches(stage, files))
                    throw new InvalidDataException("Package verification failed.");
                if (Directory.Exists(root))
                    Directory.Move(root, stage + ".invalid");
                Directory.Move(stage, root);
                return root;
            }
            finally
            {
                if (Directory.Exists(stage))
                    Directory.Delete(stage, true);
            }
        }
    }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int MessageBox(IntPtr owner, string message, string title, uint style);

    // Encode one argument for the Windows CRT/CommandLineToArgvW parsing rules.
    static string QuoteArgument(string value)
    {
        var result = new StringBuilder().Append('"');
        int slashes = 0;
        foreach (char c in value)
        {
            if (c == '\\')
            {
                slashes++;
                continue;
            }
            if (c == '"')
                result.Append('\\', slashes + 1);
            result.Append('\\', slashes);
            result.Append(c);
            slashes = 0;
        }
        return result.Append('\\', slashes * 2).Append('"').ToString();
    }

    static void ParseOptions(string[] args, out bool test, out bool mcp)
    {
        test = false;
        mcp = false;
        for (int i = 0; i < args.Length; i++)
        {
            string arg = args[i];
            if (arg == "--self-test")
                test = true;
            else if (arg == "--mcp")
                mcp = true;
            else if (arg == "--data-dir")
            {
                if (++i >= args.Length || args[i].Length == 0 || args[i].StartsWith("--", StringComparison.Ordinal))
                    throw new ArgumentException("--data-dir requires a path.");
            }
            else if (arg == "--data-dir=")
                throw new ArgumentException("--data-dir requires a path.");
            else if (arg != "--cpu" && !arg.StartsWith("--data-dir=", StringComparison.Ordinal))
                throw new ArgumentException("Supported options: --cpu, --self-test, --mcp, --data-dir <path>");
        }
    }

    static async Task ForwardStandardError(Stream source)
    {
        using (source)
        {
            try
            {
                using (var target = Console.OpenStandardError())
                    await source.CopyToAsync(target).ConfigureAwait(false);
                return;
            }
            catch (IOException) { }
            catch (ObjectDisposedException) { }

            // Keep draining if the parent closed stderr, so the child can still exit.
            await source.CopyToAsync(Stream.Null).ConfigureAwait(false);
        }
    }

    public static int Main(string[] args)
    {
        bool test = false, mcp = false;
        try
        {
            ParseOptions(args, out test, out mcp);
            string cache = test ? Environment.GetEnvironmentVariable("RP_PACKAGE_TEST_ROOT") : null;
            if (String.IsNullOrEmpty(cache))
            {
                var local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                if (String.IsNullOrEmpty(local))
                    throw new IOException("LocalAppData unavailable.");
                cache = Path.Combine(local, "RustyPlumber", "packages");
            }
            var assembly = Assembly.GetExecutingAssembly();
            string folder;
            using (var manifest = assembly.GetManifestResourceStream("files.sha256"))
            using (var payload = assembly.GetManifestResourceStream("package.zip"))
                folder = Prepare(cache, manifest, payload);
            var arguments = String.Join(" ", Array.ConvertAll(args, QuoteArgument));
            var start = new ProcessStartInfo(Path.Combine(folder, Application), arguments);
            start.UseShellExecute = false;
            // Preserve the caller's base for relative --data-dir and RP_PORTABLE_ROOT values.
            start.WorkingDirectory = Environment.CurrentDirectory;
            start.EnvironmentVariables["QT_PLUGIN_PATH"] = folder;
            start.EnvironmentVariables.Remove("QT_QPA_PLATFORM_PLUGIN_PATH");
            if (!test && String.IsNullOrEmpty(start.EnvironmentVariables["RP_PORTABLE_ROOT"]))
            {
                string exeDir = !String.IsNullOrEmpty(assembly.Location)
                    ? Path.GetDirectoryName(assembly.Location) : AppDomain.CurrentDomain.BaseDirectory;
                if (!String.IsNullOrEmpty(exeDir))
                    start.EnvironmentVariables["RP_PORTABLE_ROOT"] = exeDir;
            }

            // Redirecting one stream makes .NET pass STARTF_USESTDHANDLES; the GUI
            // child then receives the launcher's MCP stdin/stdout pipes unchanged.
            start.RedirectStandardError = mcp;
            using (var child = Process.Start(start))
            {
                if (!test && !mcp)
                    return 0;
                var stderr = mcp ? ForwardStandardError(child.StandardError.BaseStream) : null;
                child.WaitForExit();
                if (stderr != null)
                {
                    try { stderr.GetAwaiter().GetResult(); }
                    catch (IOException) { }
                    catch (ObjectDisposedException) { }
                }
                return child.ExitCode;
            }
        }
        catch (Exception error)
        {
            // Invalid MCP options must report on stderr rather than block on a dialog.
            if (test || mcp || Array.IndexOf(args, "--self-test") >= 0 || Array.IndexOf(args, "--mcp") >= 0)
                Console.Error.WriteLine(error.Message);
            else
                MessageBox(IntPtr.Zero, error.Message, "Rusty Plumber", 0x10);
            return 1;
        }
    }
}
