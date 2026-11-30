# Дополнительная проверка основного агента

Это отдельные проверочные наблюдения после отправки общего пакета исследователям. `brief.md` и `evidence.md` не менялись; чужие выводы не передавались независимым агентам.

1. `D:/Projects/NanoAgentProject/NanoAgentProject/Controllers/NanoDesktopApiController.cs:58` — ответ `meta` объявляет `Gateway: true`, `Dictation: true`, но `Voice: false`, `ImageGeneration: false`, `Avatars: false`. Отдельное право `features.avatars` в entitlements не означает существующий Desktop transport для аватара. Это подтверждает разделение server capability, workspace entitlement и client implementation.
2. `D:/Projects/PIUI/apps/desktop/src/app/nano/NanoPetStatus.svelte:42` — показ текущего sprite-компонента зависит от локальной настройки `nanoPetPreference.enabled`; родитель `ChatView.svelte:179` проверяет Nano harness и наличие snapshot. Сам этот компонент не применяет server entitlement. Нужна новая схема выдачи/скрытия аватаров для заявленного продукта.
3. `D:/Projects/PIUI/crates/piui-orchestration/src/lib.rs:1` — crate описан как deterministic coordinator: выдаёт LaunchRequest/CancelRequest, не владеет процессами, filesystem, credentials или model loop. `Coordinator` в `src/coordinator.rs:90` — pure domain coordinator. Host-интеграция сегодня отдельно в `apps/desktop/src-tauri/src/orchestration_store.rs`, `orchestration_scheduler.rs`, `orchestration_api.rs`. Переиспользование ядра не равно готовому серверу исполнения.
4. `D:/Projects/PIUI/apps/desktop/src-tauri/src/orchestration_store.rs` — текущее authoritative хранилище оркестрации использует атомарные поколения JSON, версию store 2 и locks. Нельзя называть его уже работающим SQLite scheduler по одному плану ADR-031. Это состояние запусков, а не rebuildable индекс native chat history.
5. После получения всех отчётов CodeGraph вернул текущий исходник `D:/Projects/NanoAgentProject/NanoAgentProject/Services/Hermes/HermesWorkExecutionWorker.cs`. Строки 88–165: выборка по пространствам, проверка provider access, claim и tracking активных работ; 198–272: workspace/agent, frozen snapshot, run token и вызов `IHermesRuntimeProxyService.RunWorkTurnAsync`; 286–292: перезапуск сервиса помечает работу прерванной; 325–334: проверка актуальности токена и запоминание native session. Это основание начать со спайка .NET driver + Rust core, но не доказательство идемпотентного облачного graph runner или автоматического восстановления графов. Командные задачи не следует превращать в DAG сменой названия.

Официальные источники дополнительно проверены:

- [Tauri: frontend configuration](https://v2.tauri.app/start/frontend/) — frontend agnostic, HTML/CSS/JS/WASM assets; Rust backend не требует Rust UI.
- [Tauri: capabilities](https://v2.tauri.app/security/capabilities/) — native API по умолчанию доступен bundled code; remote access отдельное явное разрешение. Объединение source code UI не требует предоставлять удалённой странице доступ к машине.
- [Svelte: custom elements](https://svelte.dev/docs/svelte/custom-elements) — путь для UI-island существует; остаются context/lifecycle/shadow DOM ограничения.
- [Blazor: JS interop](https://learn.microsoft.com/en-us/aspnet/core/blazor/javascript-interoperability/?view=aspnetcore-10.0) — .NET/JS interop существует; совместное изменение одного DOM, которым владеет Blazor, может нарушить его модель. Для острова нужен чёткий владелец subtree.

Проверки здесь — чтение исходников и официальной документации. Production endpoint, реальная подписка, render/performance, migration spike и Linux containment в этой задаче не проверялись.
