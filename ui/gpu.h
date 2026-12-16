#pragma once

#include <QOffscreenSurface>
#include <QOpenGLContext>
#include <QOpenGLFunctions>
#include <QString>

inline QString probeGpu() {
    auto previous = QOpenGLContext::currentContext();
    auto previousSurface = previous ? previous->surface() : nullptr;
    QOpenGLContext context;
    if (!context.create())
        return {};
    QOffscreenSurface surface;
    surface.setFormat(context.format());
    surface.create();
    if (!surface.isValid() || !context.makeCurrent(&surface))
        return {};
    auto raw = context.functions()->glGetString(GL_RENDERER);
    QString result = raw ? QString::fromUtf8(reinterpret_cast<const char *>(raw)).trimmed() : QString();
    context.doneCurrent();
    if (previous && previousSurface)
        previous->makeCurrent(previousSurface);
    return result;
}

inline bool softwareGpu(const QString &name) {
    const QString lower = name.toLower();
    return lower.contains(QStringLiteral("llvmpipe")) || lower.contains(QStringLiteral("softpipe")) ||
           lower.contains(QStringLiteral("swiftshader")) || lower.contains(QStringLiteral("software")) ||
           lower.contains(QStringLiteral("microsoft basic render driver")) ||
           lower.contains(QStringLiteral("gdi generic"));
}
