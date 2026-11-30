# Nano Web и Nano Desktop — исследование

12 ноября 2026. Шесть независимых исследований завершены; продуктовая реализация не выполнялась.

Начать с [итогового отчёта](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/report.md): рекомендация, пользовательские состояния, схема архитектуры, графы в облаке, серверные аватары, стили Nano/Chaos, переход без потери функций и разбор расхождений между агентами.

## Общие исходные данные

- [Бриф для всех исследователей](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/brief.md).
- [Замороженный пакет исходников и контекста](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/evidence.md).
- [Манифест исходников](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/evidence-manifest.json).

## Независимые отчёты

| Агент | Lead model | Настройка reasoning | Отчёт |
|---|---|---|---|
| Astra 1 | `gpt-6-astra` | `max` | [Astra 1](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/reports/astra-1.md) |
| Astra 2 | `gpt-6-astra` | `max` | [Astra 2](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/reports/astra-2.md) |
| Astra 3 | `gpt-6-astra` | `max` | [Astra 3](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/reports/astra-3.md) |
| Opus 1 | `claude-opus-5-5` | `max` | [Opus 1](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/reports/opus-1.md) |
| Opus 2 | `claude-opus-5-5` | `max` | [Opus 2](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/reports/opus-2.md) |
| Fable 1 | `claude-fable-5-2` | `max` | [Fable 1](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/reports/fable-1.md) |

Отчёты оставлены в исходном виде. Это предложения независимых исследователей, а не шесть принятых спецификаций. Исправления спорных утверждений и выбранные решения приведены в итоговом отчёте. Общий исходный пакет одинаков; дополнительные самостоятельные поиски могли различаться.

## Проверка результата

- [Дополнительная проверка основного агента](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/synthesis-checks.md).
- [Native Claude: модели, завершение и usage](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/claude-run-evidence.json).
- [Манифест завершения и хэши отчётов](D:/Projects/PIUI/docs/research/nano-unification-2026-11-12/research-run.json).

Claude runtime также зарегистрировал вспомогательные вызовы Haiku; они не заменяли ведущие модели. `max` относится к шести ведущим исследовательским сессиям. Сборки, product runtime, production и эксплуатационная производительность не проверялись.
