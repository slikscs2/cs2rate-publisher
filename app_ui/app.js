"use strict";

const byId = (id) => document.getElementById(id);
const postText = byId("postText");
const switches = Array.from(document.querySelectorAll(".platform-box input[type=checkbox]:not(#steamEnabled)"));
const checks = Array.from(document.querySelectorAll(".checkbox-list input[type=checkbox]"));
const log = document.querySelector(".log-list");
const chips = { Telegram: [], Facebook: [] };
const chipBoxes = { Telegram: byId("tgChips"), Facebook: byId("fbChips") };
const inputs = {
  trade: byId("tradeUrl"), api: byId("apiId"), hash: byId("apiHashInput"),
  ad: postText, interval: byId("interval"), first_run: byId("firstRun"),
  window_from: byId("windowFrom"), window_to: byId("windowTo"),
};
let state = null;
let seenNotice = 0;
let lastFeedback = "";
let dismissedUpdate = null;
let lastImageRevision = -1;
let lastImageCount = 0;
let previousLogs = "";
let currentPrompt = null;
let answeredPrompt = null;
let cancelledQR = false;
let toastTimer;

let steamTargets = [];
let openingSteamGroups = false;
let steamProfileStamp = '';
let steamDraftStamp = '';

function makeButton(label, callback, className = "btn-outline-dark") {
  const button = document.createElement("button");
  button.type = "button";
  button.className = className;
  button.textContent = label;
  button.onclick = callback;
  return button;
}

function workspaceRow(title, note, ...buttons) {
  const row = document.createElement("div");
  row.className = "workspace-row list-entry";
  const label = document.createElement("div");
  const name = document.createElement("strong");
  name.textContent = title;
  const detail = document.createElement("span");
  detail.textContent = note;
  label.append(name, detail);
  const actions = document.createElement("div");
  actions.className = "row-actions";
  actions.append(...buttons);
  row.append(label, actions);
  return row;
}

function emptyList(container, text) {
  const empty = document.createElement("p");
  empty.className = "empty-state";
  empty.textContent = text;
  container.replaceChildren(empty);
}

function showPage(name) {
  for (const button of document.querySelectorAll(".nav-btn")) {
    const chosen = button.dataset.page === name;
    button.classList.toggle("active", chosen);
    if (chosen) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
    byId("page-" + button.dataset.page).hidden = !chosen;
  }
}

function renderSteamTargets() {
  const container = byId("steamTargets");
  const profiles = state?.steam_profiles || [];
  byId("steamOpenAll").disabled = openingSteamGroups
    || !steamTargets.some(target => profiles.some(profile => profile.id === target.profile));
  if (!steamTargets.length) {
    emptyList(container, "Добавьте группу и выберите профиль.");
    return;
  }
  container.replaceChildren(...steamTargets.map((target, index) => {
    const profile = profiles.find(profile => profile.id === target.profile);
    const open = makeButton("Открыть группу", () => openSteam("steam_open_group", {profile: target.profile, url: target.url}));
    open.disabled = !profile;
    const profileSelect = document.createElement("select");
    profileSelect.className = "input no-icon";
    profileSelect.setAttribute("aria-label", "Профиль Steam для " + target.url);
    profileSelect.append(new Option("Назначить профиль", ""), ...profiles.map(item => new Option(item.label, item.id)));
    profileSelect.value = profile ? target.profile : "";
    profileSelect.onchange = () => {
      if (profileSelect.value) {
        target.profile = profileSelect.value;
        renderSteamTargets();
      }
    };
    return workspaceRow(target.url.replace("https://steamcommunity.com", ""), profile?.label || "Назначьте профиль", profileSelect, open,
      makeButton("Убрать", () => {
        steamTargets.splice(index, 1);
        renderSteamTargets();
      }, "text-action"));
  }));
}

function renderSteam(next) {
  const profiles = next.steam_profiles || [];
  const stamp = JSON.stringify(profiles);
  if (stamp !== steamProfileStamp) {
    steamProfileStamp = stamp;
    byId("steamCount").textContent = profiles.length + " из 8";
    byId("steamProfileAdd").disabled = profiles.length >= 8;
    byId("steamGroupAdd").disabled = profiles.length === 0;
    byId("goSteamSettings").hidden = profiles.length > 0;
    const select = byId("steamGroupProfile");
    const previous = select.value;
    select.replaceChildren(new Option("Выбрать профиль", ""));
    for (const profile of profiles) select.add(new Option(profile.label, profile.id));
    if (profiles.some(profile => profile.id === previous)) select.value = previous;
    const list = byId("steamProfiles");
    if (profiles.length) {
      list.replaceChildren(...profiles.map(profile => workspaceRow(profile.label, "Отдельный профиль браузера",
        makeButton("Войти в Steam", () => action("steam_signin", {profile: profile.id})),
        makeButton("Открыть аккаунт", () => openSteam("steam_open_account", {profile: profile.id}), "btn-outline-teal"),
        makeButton("Удалить", () => {
          if (window.confirm("Удалить профиль «" + profile.label + "» и его локальный сеанс Steam?")) {
            action("steam_remove", {profile: profile.id});
          }
        }, "text-action")
      )));
    } else {
      emptyList(list, "Пока нет профилей Steam.");
    }
    renderSteamTargets();
  }
  const drafts = next.steam_drafts || [];
  const draftStamp = JSON.stringify(drafts);
  if (draftStamp === steamDraftStamp) return;
  steamDraftStamp = draftStamp;
  const list = byId("steamDrafts");
  if (!drafts.length) {
    emptyList(list, "Черновики появятся после запуска цикла, если Steam включён на главной.");
    return;
  }
  list.replaceChildren(...drafts.map(draft => workspaceRow(
    draft.url.replace("https://steamcommunity.com", ""), draft.label + " · " + draft.time,
    makeButton("Скопировать текст", () => copySteamText(draft.body)),
    makeButton("Открыть группу", () => openSteam("steam_open_draft", {draft: draft.id}, draft.body), "btn-outline-teal"),
    makeButton("Убрать из очереди", () => action("steam_close_draft", {draft: draft.id}), "text-action")
  )));
}

const pill = byId("statusPill");
const statusGroup = document.createElement("div");
statusGroup.className = "status-group";
pill.before(statusGroup);
statusGroup.append(pill);
const meter = document.createElement("div");
meter.className = "native-progress";
meter.setAttribute("role", "progressbar");
meter.setAttribute("aria-label", "До следующего цикла");
meter.append(document.createElement("span"));
meter.hidden = true;
statusGroup.append(meter);

const dialog = document.createElement("dialog");
dialog.setAttribute("aria-labelledby", "desktopPromptTitle");
dialog.innerHTML = '<h2 id="desktopPromptTitle"></h2><p></p><input class="input no-icon">' +
  '<canvas width="250" height="250" aria-label="QR-код Telegram"></canvas>' +
  '<div class="prompt-actions"><button class="btn-outline-dark" type="button">Отмена</button>' +
  '<button class="btn-outline-teal" type="button">Продолжить</button></div>';
document.body.append(dialog);
const promptTitle = dialog.querySelector("h2");
const promptText = dialog.querySelector("p");
const promptInput = dialog.querySelector("input");
const qrCanvas = dialog.querySelector("canvas");
const [cancelButton, okButton] = dialog.querySelectorAll("button");

function toast(message) {
  byId("toast").textContent = message;
  byId("toast").classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => byId("toast").classList.remove("show"), 2800);
}

async function copySteamText(text) {
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    toast("Объявление скопировано. Вставьте его в Steam через Ctrl+V.");
  } catch {
    toast("Не удалось скопировать объявление. Скопируйте текст с главной или из черновика.");
  }
}

async function openSteam(command, options, text = [inputs.ad.value, inputs.trade.value]
  .map(value => value.trim()).filter(Boolean).join("\n\n")) {
  await copySteamText(text);
  await action(command, options);
}

function form() {
  const data = Object.fromEntries(Object.entries(inputs).map(([field, input]) => [field, input.value.trim()]));
  data.Telegram = chips.Telegram.join("\n");
  data.Facebook = chips.Facebook.join("\n");
  [data.Telegram_enabled, data.Facebook_enabled] = switches.map((input) => input.checked);
  [data.approved, data.startup] = checks.map((input) => input.checked);
  data.steam_enabled = byId("steamEnabled").checked;
  data.steam_targets = steamTargets;
  data.weekdays = [...byId("scheduleDays").querySelectorAll("input:checked")].map(input => Number(input.value));
  return data;
}

async function action(name, options = {}) {
  try {
    const response = await fetch("action", {
      method: "POST",
      headers: { "Content-Type": "application/json", "X-Desktop-UI": "1" },
      body: JSON.stringify({ action: name, ...options }),
    });
    if (!response.ok) throw new Error();
  } catch {
    toast("Приложение не приняло команду. Попробуйте ещё раз.");
  }
}

function counter() {
  byId("charCounter").textContent = Array.from(postText.value).length + " / 500";
}

function fillSettings(settings) {
  for (const [field, input] of Object.entries(inputs)) {
    input.value = settings[field] ?? (field === "interval" ? "65" : "");
  }
  for (const [platform, values] of Object.entries(chips)) {
    values.splice(0, values.length, ...splitAddresses(settings[platform] || ""));
    renderChips(platform);
  }
  [switches[0].checked, switches[1].checked] = [
    settings.Telegram_enabled !== false, settings.Facebook_enabled !== false,
  ];
  checks[0].checked = false;
  checks[1].checked = Boolean(settings.startup);
  byId("steamEnabled").checked = Boolean(settings.steam_enabled);
  steamTargets = Array.isArray(settings.steam_targets) ? settings.steam_targets : [];
  for (const input of byId("scheduleDays").querySelectorAll("input")) {
    input.checked = (settings.weekdays || [0,1,2,3,4,5,6]).includes(Number(input.value));
  }
  counter();
}

function splitAddresses(text) {
  return [...new Set(text.split(/\r?\n/).map((part) => part.trim()).filter(Boolean))];
}

function renderChips(platform, focusIndex = null) {
  const box = chipBoxes[platform];
  const add = box.querySelector(".chip-add-btn");
  box.querySelectorAll(".chip").forEach((item) => item.remove());
  chips[platform].forEach((value, index) => {
    const chip = document.createElement("span");
    chip.className = "chip";
    chip.append(document.createTextNode(value + " "));
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "chip-close";
    remove.setAttribute("aria-label", "Удалить адрес " + value);
    remove.textContent = "×";
    remove.onclick = () => {
      chips[platform].splice(index, 1);
      renderChips(platform, index);
    };
    chip.append(remove);
    box.insertBefore(chip, add);
  });
  if (focusIndex !== null) (box.querySelectorAll(".chip-close")[focusIndex] || add).focus();
}

function renderImages(images, revision) {
  if (revision === lastImageRevision) return;
  lastImageRevision = revision;
  const grid = byId("thumbsGrid");
  const add = byId("thumbAddBtn");
  const previousScroll = grid.scrollTop;
  grid.querySelectorAll(".thumb-card").forEach((item) => item.remove());
  images.forEach((name, index) => {
    const figure = document.createElement("div");
    figure.className = "thumb-card";
    const image = document.createElement("img");
    image.alt = name;
    image.loading = "lazy";
    image.src = "thumb/" + revision + "/" + index;
    const filename = document.createElement("span");
    filename.className = "thumb-name";
    filename.textContent = name;
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "thumb-remove";
    remove.setAttribute("aria-label", "Убрать скриншот " + name);
    remove.textContent = "×";
    remove.onclick = () => action("remove", { index, revision });
    figure.append(image, filename, remove);
    grid.insertBefore(figure, add);
  });
  grid.scrollTop = images.length > lastImageCount ? grid.scrollHeight : previousScroll;
  lastImageCount = images.length;
  byId("clearScreenshotsBtn").disabled = images.length === 0;
}

function renderLogs(entries) {
  const filter = byId("journalFilter").value;
  if (filter !== "all") entries = entries.filter(entry => entry.kind === filter);
  const stamp = JSON.stringify(entries);
  if (stamp === previousLogs) return;
  previousLogs = stamp;
  const follow = log.scrollTop + log.clientHeight >= log.scrollHeight - 8;
  const fragment = document.createDocumentFragment();
  for (const entry of entries) {
    const row = document.createElement("div");
    row.className = "log-row";
    const dot = document.createElement("span");
    const kind = { success: ["ok", "✓"], error: ["error", "×"], moderation: ["moderation", "◷"] }[entry.kind];
    dot.className = "log-status-dot " + (kind?.[0] || "wait");
    dot.textContent = kind?.[1] || "·";
    dot.setAttribute("aria-hidden", "true");
    const time = document.createElement("span");
    time.className = "log-time";
    time.textContent = entry.time;
    const message = document.createElement("span");
    message.className = "log-message";
    message.textContent = entry.message;
    row.append(dot, time, message, document.createElement("span"));
    fragment.append(row);
  }
  if (entries.length) log.replaceChildren(fragment);
  else emptyList(log, "В этой категории пока нет событий.");
  if (follow) log.scrollTop = log.scrollHeight;
}

function dialogOpen(kind, title, text, { masked = false, onDone } = {}) {
  currentPrompt = { kind, onDone };
  promptTitle.textContent = title;
  promptText.textContent = text;
  qrCanvas.hidden = kind !== "qr";
  promptInput.hidden = kind === "qr";
  okButton.hidden = kind === "qr";
  promptInput.type = masked ? "password" : "text";
  promptInput.value = "";
  if (!dialog.open) dialog.showModal();
  if (!promptInput.hidden) promptInput.focus();
}

function finishPrompt(confirm) {
  const prompt = currentPrompt;
  const value = confirm ? promptInput.value : null;
  currentPrompt = null;
  promptInput.value = "";
  if (dialog.open) dialog.close();
  prompt?.onDone?.(value);
}

function renderAuth(qr, prompt) {
  if (!qr) cancelledQR = false;
  if (prompt) {
    const [id, text, masked] = prompt;
    if (answeredPrompt !== id && currentPrompt?.kind !== id) {
      dialogOpen(id, "Вход в Telegram", text, { masked, onDone: (value) => {
        answeredPrompt = id;
        action("answer", { id, value });
      } });
    }
    return;
  }
  if (qr?.length && !cancelledQR) {
    if (currentPrompt?.kind !== "qr") {
      dialogOpen("qr", "Вход в Telegram", "Настройки → Устройства → Подключить устройство",
                 { onDone: () => { cancelledQR = true; action("stop"); } });
    }
    const pixels = qr.length * 5;
    qrCanvas.width = qrCanvas.height = pixels;
    const context = qrCanvas.getContext("2d");
    context.fillStyle = "#fff";
    context.fillRect(0, 0, pixels, pixels);
    context.fillStyle = "#071118";
    qr.forEach((row, y) => row.forEach((black, x) => {
      if (black) context.fillRect(x * 5, y * 5, 5, 5);
    }));
    return;
  }
  if (currentPrompt && !currentPrompt.kind.startsWith("address:")) {
    currentPrompt = null;
    promptInput.value = "";
    if (dialog.open) dialog.close();
  }
}


let editorRevision = null;
let campaignStamp = "";
let deliveryStamp = "";

function renderCampaigns(campaigns) {
  const stamp = JSON.stringify(campaigns);
  if (stamp === campaignStamp) return;
  campaignStamp = stamp;
  const picker = byId("campaignSelect");
  const selected = picker.value;
  const known = new Set([...picker.options].map(option => option.value));
  const added = campaigns.filter(item => !known.has(item.id));
  picker.replaceChildren(new Option("Новая кампания", ""), ...campaigns.map(item => new Option(item.name, item.id)));
  if (campaigns.some(item => item.id === selected)) picker.value = selected;
  else if (added.length === 1 && known.size > 0) picker.value = added[0].id;
  byId("campaignExport").disabled = campaigns.length === 0;
  syncCampaignName();
}

function syncCampaignName() {
  const picker = byId("campaignSelect");
  byId("campaignName").value = picker.value ? picker.selectedOptions[0].textContent : "";
  byId("campaignDelete").disabled = !picker.value;
  byId("campaignLoad").disabled = !picker.value || Boolean(state?.busy);
}

function showPreview() {
  const platform = byId("previewPlatform").value;
  const config = form();
  const body = [config.ad, config.trade].filter(Boolean).join("\n\n");
  const attachments = platform === "Steam" ? [] : [...document.querySelectorAll("#thumbsGrid .thumb-card img")];
  const addresses = platform === "Steam" ? config.steam_targets.map(item => item.url)
    : splitAddresses(config[platform]);
  byId("previewBody").textContent = body || "Добавьте текст объявления.";
  byId("previewRecipients").textContent = addresses.length ? addresses.join(" · ") : "Адресаты пока не добавлены.";
  byId("previewTitle").hidden = platform !== "Steam";
  if (platform === "Steam") {
    byId("previewTitle").textContent = body.split(/\r?\n/).find(line => line.trim())?.trim().slice(0, 80) || "";
  }
  const previewImages = byId("previewImages");
  const messages = [];
  if (platform === "Telegram" && body.length > (attachments.length ? 1024 : 4096)) {
    messages.push(attachments.length ? "Подпись может превышать лимит Telegram для обычного аккаунта." : "Сообщение превышает 4096 символов.");
  }
  if (attachments.some(img => img.complete && !img.naturalWidth)) messages.push("Есть недоступные скриншоты.");
  if (platform === "Steam" && document.querySelector("#thumbsGrid .thumb-card")) messages.push("В Steam подготовится только текст.");
  byId("previewWarnings").textContent = messages.join(" ");
  byId("previewWarnings").hidden = !messages.length;
  previewImages.replaceChildren(...attachments.map(img => img.cloneNode(false)));
}

function renderDeliveries(items) {
  const stamp = JSON.stringify([items, state.busy, byId("deliveryFilter").value]);
  if (stamp === deliveryStamp) return;
  deliveryStamp = stamp;
  const statuses = {
    published:"Опубликовано", failed:"Ошибка до отправки", unknown:"Результат не подтверждён",
    moderation:"На модерации", prepared:"Форма заполнена", draft:"Черновик готов",
    declined:"Отклонено", removed:"Удалено",
  };
  const filter = byId("deliveryFilter").value;
  const rows = items.filter(item => !filter || item.platform === filter);
  const list = byId("deliveryRows");
  if (!rows.length) {
    emptyList(list, "Здесь появятся результаты для отдельных чатов и групп.");
    return;
  }
  list.replaceChildren(...rows.map(item => {
    const buttons = [];
    if (item.retry) {
      const retry = makeButton("Повторить отправку", () => {
        if (window.confirm("Повторить отправку только в " + item.target + "? Убедитесь, что публикация разрешена.")) {
          action("retry_delivery", {delivery: item.id, form: {...form(), approved: true}});
        }
      });
      retry.disabled = state.busy;
      buttons.push(retry);
    }
    const detail = [statuses[item.status] || item.status, item.time, item.detail].filter(Boolean).join(" · ");
    return workspaceRow(item.platform + " · " + item.target, detail, ...buttons);
  }));
}
function render(next) {
  const loadEditor = !state || next.editor_revision !== editorRevision;
  if (loadEditor) {
    fillSettings(next.settings);
    byId("appVersion").textContent = "v" + next.version;
    editorRevision = next.editor_revision;
  }
  if (next.update_version && next.update_version !== state?.update_version) {
    byId("updateTitle").textContent = "Доступно обновление CS2RATE Publisher " + next.update_version;
  }
  byId("updateBanner").hidden = !next.update_version || next.update_version === dismissedUpdate;
  const install = byId("installUpdate");
  install.disabled = next.busy;
  install.title = next.busy && !next.updating ? "Остановите текущую операцию для обновления" : "";
  install.textContent = next.updating ? "Загрузка…" : "Обновить";
  byId("dismissUpdate").disabled = next.updating;
  state = next;
  if (loadEditor) renderSteamTargets();
  renderCampaigns(next.campaigns || []);
  byId("campaignLoad").disabled = !byId("campaignSelect").value || next.busy;
  renderDeliveries(next.deliveries || []);
  document.body.classList.toggle("no-motion", !next.motion);
  pill.querySelector("span").textContent = next.phase === "waiting"
    ? next.status + " · " + next.countdown : next.status;
  const moving = next.phase === "publishing" && next.motion;
  meter.hidden = next.phase === "idle" || (next.phase === "publishing" && !next.motion);
  meter.classList.toggle("busy", moving);
  meter.firstElementChild.style.width = moving ? "" : (next.progress * 100) + "%";
  if (next.phase === "waiting") meter.setAttribute("aria-valuenow", Math.round(next.progress * 100));
  else meter.removeAttribute("aria-valuenow");
  byId("launchBtn").disabled = next.busy;
  byId("fbLoginBtn").disabled = next.busy;
  byId("stopBtn").disabled = !next.busy;
  byId("checkSendsBtn").disabled = !next.can_verify;
  byId("checkSendsBtn").querySelector("span").textContent = "Проверить отправки (" + next.pending + ")";
  if (next.notice && next.notice.id !== seenNotice) {
    seenNotice = next.notice.id;
    toast(next.notice.message);
  } else if (next.feedback && next.feedback !== lastFeedback) {
    toast(next.feedback);
  }
  lastFeedback = next.feedback;
  renderImages(next.images, next.image_revision);
  renderLogs(next.logs);
  renderSteam(next);
  byId("metricSent").textContent = next.logs.filter(entry => entry.kind === "success"
    && /Публикация в Telegram|Объявление опубликовано/.test(entry.message)).length;
  byId("metricPending").textContent = next.pending;
  byId("metricErrors").textContent = next.logs.filter(entry => entry.kind === "error").length;
  byId("metricDrafts").textContent = next.steam_drafts.length;
  byId("timerDigits").textContent = next.phase === "waiting" ? next.countdown : "–:–:–";
  byId("timerStatus").textContent = !next.busy ? "Расписание остановлено" : next.status;
  if (next.phase === "publishing") byId("timerProgress").removeAttribute("value");
  else byId("timerProgress").value = next.progress;
  renderAuth(next.qr, next.prompt);
}

async function poll() {
  try {
    const response = await fetch("state", { headers: { "X-Desktop-UI": "1" }, cache: "no-store" });
    if (response.ok) render(await response.json());
  } catch {
    // The local backend may be closing while this poll is pending.
  } finally {
    setTimeout(poll, 350);
  }
}

postText.addEventListener("input", counter);
byId("copyTradeUrl").onclick = async () => {
  if (byId("tradeUrl").value && navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(byId("tradeUrl").value);
      toast("Ссылка Steam скопирована");
    } catch { toast("Выделите ссылку и нажмите Ctrl+C."); }
  }
};
byId("toggleApiHash").onclick = () => {
  inputs.hash.type = inputs.hash.type === "password" ? "text" : "password";
};
for (const [platform, box] of Object.entries(chipBoxes)) {
  box.querySelector(".chip-add-btn").onclick = () => dialogOpen(
    "address:" + platform, "Добавить адрес", "Вставьте адрес для " + platform + ".",
    { onDone: (value) => {
      if (!value) return;
      chips[platform].splice(0, chips[platform].length, ...new Set([...chips[platform], ...splitAddresses(value)]));
      renderChips(platform);
    } },
  );
}
const authTabs = Array.from(document.querySelectorAll(".auth-tab"));
const phonePanel = byId("panel-phone");
const phoneButton = document.createElement("button");
phoneButton.textContent = "Продолжить вход";
phoneButton.className = "btn-outline-teal";
phonePanel.querySelector("input").replaceWith(phoneButton);
phoneButton.onclick = () => action("telegram", { form: form(), by_phone: true });
byId("panel-qr").querySelector("button").onclick = () => action("telegram", { form: form(), by_phone: false });
authTabs.forEach((tab) => tab.addEventListener("click", () => {
  authTabs.forEach((item) => item.classList.toggle("active", item === tab));
  byId("panel-api").style.display = tab.dataset.tab === "api" ? "grid" : "none";
  for (const name of ["phone", "qr"]) byId("panel-" + name).classList.toggle("active", tab.dataset.tab === name);
}));

byId("pickScreenshotsBtn").onclick = byId("thumbAddBtn").onclick = () => action("choose");
byId("thumbAddBtn").setAttribute("aria-label", "Добавить скриншоты");
byId("clearScreenshotsBtn").onclick = () => action("clear");
byId("saveBtn").onclick = () => action("save", { form: form() });
byId("launchBtn").onclick = () => action("start", { form: form() });
byId("stopBtn").onclick = () => action("stop");
byId("checkSendsBtn").onclick = () => action("verify", { form: form() });
byId("fbLoginBtn").onclick = () => action("facebook");
byId("statusPill").onclick = () => showPage("timer");
for (const button of document.querySelectorAll(".nav-btn")) {
  button.onclick = () => showPage(button.dataset.page);
}
const logCard = document.querySelector(".log-card");
const filterWrap = document.createElement("label");
filterWrap.className = "journal-filter";
filterWrap.textContent = "Показать";
const filter = document.createElement("select");
filter.id = "journalFilter";
filter.className = "input no-icon";
for (const [label, value] of [["Все события", "all"], ["Ошибки", "error"], ["Успешные", "success"], ["На модерации", "moderation"]]) {
  filter.add(new Option(label, value));
}
filter.onchange = () => renderLogs(state?.logs || []);
filterWrap.append(filter);
logCard.querySelector(".log-header-actions").prepend(filterWrap);
byId("analyticsJournal").append(logCard);
byId("timerFields").append(document.querySelector(".schedule-grid"));
byId("telegramSettings").append(document.querySelector(".auth-tabs"), byId("panel-api"),
  byId("panel-phone"), byId("panel-qr"));
byId("facebookSettings").append(byId("fbLoginBtn"));
byId("appSettings").append(checks[1].closest("label"));
byId("aboutSite").onclick = () => action("about_site");
for (const [index, day] of ["Пн","Вт","Ср","Чт","Пт","Сб","Вс"].entries()) {
  const label = document.createElement("label");
  const input = document.createElement("input");
  input.type = "checkbox";
  input.value = index;
  input.checked = true;
  label.append(input, day);
  byId("scheduleDays").append(label);
}
const campaignPicker = byId("campaignSelect");
campaignPicker.onchange = syncCampaignName;
byId("campaignSave").onclick = () => action("campaign_save", {
  campaign: campaignPicker.value || null, campaign_name: byId("campaignName").value, form: form(),
});
byId("campaignLoad").onclick = () => action("campaign_load", {campaign: campaignPicker.value, form: form()});
byId("campaignDelete").onclick = () => {
  if (campaignPicker.value && window.confirm("Удалить сохранённую кампанию?")) {
    action("campaign_delete", {campaign: campaignPicker.value});
  }
};
byId("campaignExport").onclick = () => action("campaign_export");
byId("campaignImport").onclick = () => action("campaign_import");
byId("deliveryFilter").onchange = () => renderDeliveries(state?.deliveries || []);
byId("previewOpen").onclick = () => { showPreview(); byId("previewDialog").showModal(); };
byId("previewPlatform").onchange = showPreview;
byId("previewClose").onclick = () => byId("previewDialog").close();
byId("downloadUpdate").onclick = () => action("download_update");
byId("installUpdate").onclick = () => action("install_update", { form: form() });
byId("dismissUpdate").onclick = () => {
  dismissedUpdate = state?.update_version;
  byId("updateBanner").hidden = true;
};
byId("goSteamSettings").onclick = () => {
  showPage("settings");
  byId("steamProfileName").focus();
};
byId("steamOpenAll").onclick = async () => {
  openingSteamGroups = true;
  byId("steamOpenAll").disabled = true;
  try {
    const body = [inputs.ad.value, inputs.trade.value].map(value => value.trim()).filter(Boolean).join("\n\n");
    await openSteam("steam_open_all", {targets: steamTargets, body}, body);
  } finally {
    openingSteamGroups = false;
    renderSteamTargets();
  }
};
byId("steamProfileForm").onsubmit = async event => {
  event.preventDefault();
  const input = byId("steamProfileName");
  const confirm = byId("steamProfileConfirm");
  await action("steam_add", {label: input.value.trim(), confirmed: confirm.checked});
  input.value = "";
  confirm.checked = false;
};
byId("steamTargetForm").onsubmit = event => {
  event.preventDefault();
  const input = byId("steamGroupUrl");
  const url = new URL(input.value.trim());
  if (url.protocol !== "https:" || url.host !== "steamcommunity.com" || url.username || url.password
      || !/^\/(?:groups\/[a-z\d_.-]+|gid\/\d+)(?:\/discussions(?:\/\d+)?)?\/?$/i.test(url.pathname)) {
    toast("Укажите ссылку на группу Steam или её раздел обсуждений.");
    return;
  }
  const target = url.origin + url.pathname.replace(/\/$/, "").toLowerCase();
  const group = target.split("/").slice(0, 5).join("/");
  if (steamTargets.some(entry => entry.url.split("/").slice(0, 5).join("/") === group)) {
    toast("Для этой группы уже выбран профиль.");
    return;
  }
  steamTargets.push({profile: byId("steamGroupProfile").value, url: target});
  input.value = "";
  renderSteamTargets();
};
showPage("home");
cancelButton.onclick = () => finishPrompt(false);
okButton.onclick = () => finishPrompt(true);
dialog.addEventListener("cancel", (event) => { event.preventDefault(); finishPrompt(false); });
promptInput.addEventListener("keydown", (event) => {
  if (event.key === "Enter") { event.preventDefault(); finishPrompt(true); }
});
for (const [input, text] of [[switches[0], "Telegram"], [switches[1], "Facebook"]]) {
  input.setAttribute("aria-label", "Включить " + text);
}
poll();
