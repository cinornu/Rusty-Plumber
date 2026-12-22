#pragma once
#include <QFuture>
#include <QPromise>
#include <QThreadPool>
#include <memory>
#include <type_traits>
#include <utility>

template <typename Fn>
auto runAsync(Fn &&fn) -> QFuture<std::invoke_result_t<std::decay_t<Fn>>> {
    using Result = std::invoke_result_t<std::decay_t<Fn>>;
    QPromise<Result> promise;
    auto future = promise.future();
    promise.start();
    auto task = std::make_shared<std::pair<QPromise<Result>, std::decay_t<Fn>>>(
        std::move(promise), std::forward<Fn>(fn));
    QThreadPool::globalInstance()->start([task = std::move(task)]() mutable {
        try {
            if constexpr (std::is_void_v<Result>) {
                task->second();
            } else {
                task->first.addResult(task->second());
            }
        } catch (...) {
            // Deliver a safe default result instead of propagating exceptions into Qt slots or destructors.
            if constexpr (!std::is_void_v<Result>) {
                task->first.addResult(Result{});
            }
        }
        task->first.finish();
    });
    return future;
}
