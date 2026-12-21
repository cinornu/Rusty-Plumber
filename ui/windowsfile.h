#pragma once
#include <windows.h>
#include <ole2.h>
#include <shobjidl.h>
#include <string>

enum class FileChoice { Open, Folder, SaveLog };
inline bool windowsPath(HWND owner, FileChoice choice, const std::wstring &title, std::wstring &result,
                        const std::wstring &fileName = {}, const std::wstring &label = {},
                        const std::wstring &type = {}, const std::wstring &warning = {}) {
    const HRESULT oleHr = OleInitialize(nullptr);
    if (FAILED(oleHr) && oleHr != RPC_E_CHANGED_MODE)
        return false;
    const bool needUninit = SUCCEEDED(oleHr);
    const bool save = choice == FileChoice::SaveLog;
    IFileDialog *dialog = nullptr;
    IFileDialogCustomize *custom = nullptr;
    IShellItem *item = nullptr;
    PWSTR path = nullptr;
    COMDLG_FILTERSPEC filter{type.c_str(), L"*.log"};
    auto hr =
        CoCreateInstance(save ? CLSID_FileSaveDialog : CLSID_FileOpenDialog, nullptr,
                         CLSCTX_INPROC_SERVER, IID_IFileDialog, reinterpret_cast<void **>(&dialog));
    DWORD options = FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR | FOS_DONTADDTORECENT;
    if (!save)
        options |= choice == FileChoice::Folder ? FOS_PICKFOLDERS : FOS_FILEMUSTEXIST;
    if (SUCCEEDED(hr))
        hr = dialog->SetOptions(options);
    if (SUCCEEDED(hr))
        hr = dialog->SetTitle(title.c_str());
    if (save && SUCCEEDED(hr))
        hr = dialog->SetFileNameLabel(label.c_str());
    if (save && SUCCEEDED(hr))
        hr = dialog->SetFileTypes(1, &filter);
    if (save && SUCCEEDED(hr))
        hr = dialog->SetDefaultExtension(L"log");
    if (save && SUCCEEDED(hr))
        hr = dialog->SetFileName(fileName.c_str());
    if (save && SUCCEEDED(hr))
        hr = dialog->QueryInterface(IID_IFileDialogCustomize, reinterpret_cast<void **>(&custom));
    if (save && SUCCEEDED(hr))
        hr = custom->AddText(100, warning.c_str());
    if (SUCCEEDED(hr))
        hr = dialog->Show(owner);
    if (SUCCEEDED(hr))
        hr = dialog->GetResult(&item);
    if (SUCCEEDED(hr))
        hr = item->GetDisplayName(SIGDN_FILESYSPATH, &path);
    if (SUCCEEDED(hr) && path)
        result = path;
    CoTaskMemFree(path);
    if (item)
        item->Release();
    if (custom)
        custom->Release();
    if (dialog)
        dialog->Release();
    if (needUninit)
        OleUninitialize();
    return SUCCEEDED(hr) || hr == HRESULT_FROM_WIN32(ERROR_CANCELLED);
}
