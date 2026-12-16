# CS2RATE Publisher

**Приложение для Windows, разработанное для проекта [CS2RATE.PRO](https://cs2rate.pro/).**

CS2RATE Publisher помогает подготовить объявление об обмене скинами, добавить скриншоты, выбрать площадки и отслеживать результаты публикаций.

[![Скачать для Windows](https://img.shields.io/badge/Скачать%20для%20Windows-EXE-007d72?style=for-the-badge)](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher.exe)

[Скачать EXE](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher.exe) · [Скачать ZIP](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Windows.zip) · [Исходники ZIP](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Rust_Source.zip) · [Обновления](updates/) · [Страница проекта](https://slikscs2.github.io/cs2rate-publisher/)

![Главная страница CS2RATE Publisher](publisher.png)

## Установка на Windows

1. Скачай [EXE](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher.exe) и запусти файл напрямую. Если удобнее архив, скачай [ZIP](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Windows.zip).
2. Если скачал ZIP, распакуй его в постоянную папку и запусти **CS2RATE Publisher.exe**. Нужен установленный Google Chrome или Microsoft Edge. Rust и Python для запуска готовой сборки не требуются.
3. При обновлении закрой старую версию перед запуском новой. Настройки и браузерные профили хранятся в `%LOCALAPPDATA%\CS2TradePublisher`.

## Обновление приложения

Начиная с v2.5.4, кнопка «Обновить» скачивает EXE, проверяет SHA-256, заменяет исполняемый файл и перезапускает программу. Если новая версия не откроет интерфейс, запускается прежняя. Настройки, сохранённые аккаунты и список групп остаются в папке данных. Кнопка «Скачать EXE» позволяет установить обновление вручную.

## Как пользоваться

- **Главная.** Напиши объявление, добавь ссылку на обмен и скриншоты. Укажи чаты Telegram, группы Facebook и группы Steam.
- **Настройки.** Для Telegram укажи API ID и API Hash, затем войди по QR-коду или номеру телефона. Для Facebook нажми «Войти в Facebook» и заверши вход в открывшемся браузере.
- **Steam.** В настройках можно создать до восьми отдельных браузерных профилей. Используй свои дополнительные аккаунты и не заходи с основного. Вводи логин, пароль и Steam Guard на странице Steam. На главной назначь профиль каждой группе и нажми «Открыть все группы Steam». Приложение заполнит доступные формы. Проверь текст и нажми «Опубликовать» в Steam.
- **Таймер.** Укажи время первого запуска и интервал. Если первое время пустое, цикл начинается сразу. Для работы по расписанию оставь приложение открытым.
- **Аналитика.** Здесь находятся журнал отправок и фильтры ошибок, успешных публикаций и модерации.

Если Steam не показал форму, проверь вход и право публиковать в группе. Если окно профиля уже было открыто отдельно, закрой его и повтори «Открыть все группы Steam».

## Исходники и сборка

| Путь | Содержимое |
| --- | --- |
| [`src/`](src/) | Приложение на Rust и сценарии браузерных форм |
| [`app_ui/`](app_ui/) | HTML, CSS и JavaScript интерфейса |
| [`updates/`](updates/) | Журнал версий и ссылки на выпуски |

На Windows установи актуальный Rust MSVC и Visual Studio Build Tools с компонентами C++. Из корня репозитория в Developer PowerShell выполни:

```powershell
cargo build --release --locked
cargo test --release --locked
```

Сборка появится в `target\release\cs2-trade-publisher.exe`.

## Авторство

**CS2RATE Publisher создан для проекта CS2RATE.PRO.** Запрещено присваивать авторство проекта, выдавать его идею, дизайн или материалы за свои. При упоминании приложения указывайте [CS2RATE.PRO](https://cs2rate.pro/) и ссылку на оригинальную страницу.
