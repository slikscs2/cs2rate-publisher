# CS2RATE Publisher

**Приложение для Windows, разработанное для проекта [CS2RATE.PRO](https://cs2rate.pro/).**

CS2RATE Publisher помогает подготовить объявление об обмене скинами, добавить скриншоты, выбрать площадки и отслеживать результаты публикаций.

[![Скачать для Windows](https://img.shields.io/badge/Установщик%20Windows-MSI-007d72?style=for-the-badge)](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Setup.msi)

[Установщик Windows](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Setup.msi) · [Портативный EXE](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher.exe) · [ZIP](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Windows.zip) · [Исходники ZIP](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Rust_Source.zip) · [Обновления](updates/) · [Страница проекта](https://slikscs2.github.io/cs2rate-publisher/)

![Главная страница CS2RATE Publisher](publisher.png)

## Установка на Windows

1. Скачай [установщик MSI](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Setup.msi) и открой его. Программа устанавливается для текущего пользователя и появляется в меню «Пуск».
2. Для запуска из папки скачай [портативный EXE](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher.exe) или распакуй [ZIP](https://github.com/slikscs2/cs2rate-publisher/releases/latest/download/CS2RATE_Publisher_Windows.zip). Нужен установленный Google Chrome или Microsoft Edge. Rust и Python для запуска готовой сборки не требуются.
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

## Кампании и резервные копии

- Сохраните на главной текст, скриншоты, площадки и расписание в кампанию. Откройте нужную кампанию перед запуском.
- В предпросмотре можно переключить площадку, увидеть текст, адресатов, доступные скриншоты и замечания.
- В таймере укажите дни недели и часы работы. Следующий цикл переносится на ближайшее разрешённое время.
- В аналитике доступен последний результат по каждому чату или группе. Повтор доступен при ошибке до отправки. Неподтверждённые публикации Facebook проверяются через «Проверить отправки».
- В настройках можно экспортировать и импортировать кампании со скриншотами. После переноса на другой ПК подключите аккаунты и заново назначьте профили Steam.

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

Установщик собирается из [installer/Publisher.wxs](installer/Publisher.wxs) с помощью WiX Toolset 3.14.

## Авторство

**CS2RATE Publisher создан для проекта CS2RATE.PRO.** Запрещено присваивать авторство проекта, выдавать его идею, дизайн или материалы за свои. При упоминании приложения указывайте [CS2RATE.PRO](https://cs2rate.pro/) и ссылку на оригинальную страницу.
