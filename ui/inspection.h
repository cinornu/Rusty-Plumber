#pragma once
#include "dialogs.h"
#include <optional>
#ifdef Q_OS_WIN
#include <qt_windows.h>
#endif

struct PingReply {
    double ms;
    bool less;
    QString display() const {
        return (less ? "<" : "") + QString::number(ms, 'f', ms == int(ms) ? 0 : 2) + " ms";
    }
    QColor color() const { return QColor(ms < 100 ? "#52dc94" : ms < 250 ? "#f5c84c" : "#ff6b75"); }
};

inline std::optional<PingReply> parsePingReply(const QByteArray &output) {
    static const QRegularExpression latency(R"(([=<])\s*(\d+(?:[.,]\d+)?)\s*ms\b)",
                                            QRegularExpression::CaseInsensitiveOption);
    for (const auto &line : output.split('\n')) {
        if (!line.contains(':'))
            continue;
        auto matches = latency.globalMatch(QString::fromLatin1(line));
        if (!matches.hasNext())
            continue;
        const auto match = matches.next();
        if (!matches.hasNext())
            return PingReply{match.captured(2).replace(',', '.').toDouble(), match.captured(1) == "<"};
    }
    return {};
}

inline QString pingProgram() {
#ifdef Q_OS_WIN
    wchar_t path[MAX_PATH];
    const auto length = GetSystemDirectoryW(path, MAX_PATH);
    if (!length || length >= MAX_PATH)
        return {};
    return QString::fromWCharArray(path, length) + "/PING.EXE";
#else
    return QStandardPaths::findExecutable("ping", {"/usr/bin", "/bin"});
#endif
}

class SessionInspection final : public QDialog {
    const bool details;
    const int port;
    Captions captions;
    QString target;
    QLabel ip, user, phase, light, latency, samples;
    QProcess ping{this};
    QTimer next, limit;
    int sent = 0, received = 0;
    bool unavailable = true, expired = false, obsolete = false;
    std::optional<PingReply> reply;

    void display() {
        const auto red = QColor("#ff6b75");
        const auto color = unavailable || !sent ? QColor("#9dafc2") : reply ? reply->color() : red;
        light.setStyleSheet("background:" + color.name() + "; border-radius: 5px;");
        latency.setText(unavailable ? UiText::tr("Ping unavailable")
                        : !sent     ? UiText::tr("Checking")
                        : reply     ? reply->display()
                                    : UiText::tr("No reply"));
        samples.setText(
            UiText::tr("Sent %1 · Received %2 · Lost %3").arg(sent).arg(received).arg(sent - received));
    }
    void probe() {
        if (target.isEmpty())
            return;
        obsolete = false;
        expired = false;
#ifdef Q_OS_WIN
        ping.setArguments({"-n", "1", "-w", "2000", target});
#else
        ping.setArguments({"-n", "-c", "1", "-W", "2", target});
#endif
        if (ping.program().isEmpty()) {
            unavailable = true;
            display();
            return;
        }
        limit.start(3000);
        ping.start(QIODevice::ReadOnly);
    }

  public:
    SessionInspection(QWidget *parent, const QString &host, int port, bool info)
        : QDialog(parent), details(info), port(port) {
        setAttribute(Qt::WA_DeleteOnClose);
        setMinimumWidth(330);
        captions.bind(this,
                      info ? QT_TRANSLATE_NOOP("UiText", "Session information")
                           : QT_TRANSLATE_NOOP("UiText", "Check connection"),
                      "windowTitle");
        auto form = new QFormLayout(this);
        form->setContentsMargins(18, 16, 18, 16);
        form->setSpacing(12);
        auto row = [&](const char *title, QLabel *value) {
            value->setTextFormat(Qt::PlainText);
            value->setTextInteractionFlags(Qt::TextSelectableByMouse);
            value->setWordWrap(true);
            form->addRow(captions.bind(new QLabel, title), value);
        };
        row(QT_TRANSLATE_NOOP("UiText", "Host"), new QLabel(siteAddress(host, port)));
        row(QT_TRANSLATE_NOOP("UiText", "IP address"), &ip);
        if (details) {
            user.setText("—");
            row(QT_TRANSLATE_NOOP("UiText", "Username"), &user);
        }
        row(QT_TRANSLATE_NOOP("UiText", "SSH status"), &phase);
        auto line = new QHBoxLayout;
        light.setFixedSize(10, 10);
        latency.setObjectName("latency");
        latency.setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Preferred);
        latency.setTextFormat(Qt::PlainText);
        line->addWidget(&light);
        line->addWidget(&latency);
        form->addRow(captions.bind(new QLabel, QT_TRANSLATE_NOOP("UiText", "Ping")), line);
        if (!details) {
            form->addRow(&samples);
            auto hint = captions.bind(
                new QLabel, QT_TRANSLATE_NOOP("UiText", "A host may block ping even when SSH works."));
            hint->setWordWrap(true);
            form->addRow(hint);
        }
        auto close = new QDialogButtonBox(QDialogButtonBox::Close);
        connect(close, &QDialogButtonBox::rejected, this, &QDialog::reject);
        form->addRow(close);
        next.setSingleShot(true);
        limit.setSingleShot(true);
        connect(&next, &QTimer::timeout, this, &SessionInspection::probe);
        connect(&limit, &QTimer::timeout, this, [this] {
            expired = true;
            ping.kill();
        });
        ping.setProgram(pingProgram());
#ifndef Q_OS_WIN
        auto env = QProcessEnvironment::systemEnvironment();
        env.insert("LC_ALL", "C");
        ping.setProcessEnvironment(env);
#endif
        connect(&ping, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
            if (error != QProcess::FailedToStart)
                return;
            limit.stop();
            if (obsolete) {
                probe();
                return;
            }
            unavailable = true;
            display();
        });
        connect(&ping, &QProcess::finished, this, [this](int code, QProcess::ExitStatus status) {
            limit.stop();
            const auto output = ping.readAllStandardOutput();
            ping.readAllStandardError();
            if (obsolete) {
                if (!target.isEmpty())
                    next.start(0);
                return;
            }
            reply = code == 0 && !expired ? parsePingReply(output) : std::nullopt;
            unavailable = !expired && (status != QProcess::NormalExit || code > 1);
            if (!unavailable) {
                ++sent;
                received += reply.has_value();
                next.start(2000);
            }
            display();
        });
    }
    void updateSession(const QString &text, const QString &address, const QString &account) {
        phase.setText(text);
        if (details)
            user.setText(account.isEmpty() ? "—" : account);
        ip.setText(address.isEmpty() ? "—" : siteAddress(address, port));
        if (target != address) {
            target = address;
            sent = received = 0;
            reply.reset();
            next.stop();
            limit.stop();
            unavailable = target.isEmpty();
            if (ping.state() == QProcess::NotRunning)
                probe();
            else {
                obsolete = true;
                ping.kill();
            }
        }
        display();
    }
    void retranslate() {
        captions.refresh();
        display();
    }
    ~SessionInspection() override {
        ping.disconnect(this);
        if (ping.state() != QProcess::NotRunning)
            ping.kill();
    }
};
