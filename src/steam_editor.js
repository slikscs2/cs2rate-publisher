((target, body) => {
    const expected = new URL(target);
    const normalized = value => value.replace(/\/+$/, "").toLowerCase();
    if (location.origin !== expected.origin || normalized(location.pathname) !== normalized(expected.pathname)
        || document.readyState === "loading") return "waiting";

    const visible = field => field && !field.disabled && !field.readOnly
        && field.getClientRects().length > 0 && getComputedStyle(field).visibility === "visible";
    const discussion = /\/discussions(?:\/|$)/i.test(expected.pathname);
    const area = discussion ? document.querySelector(".forum_area [id$='_newtopic_area']") : null;
    if (discussion && area && !area.getClientRects().length) {
        const open = [...document.querySelectorAll("a[href], [onclick]")].find(button => visible(button)
            && (/^javascript:Forum_CreateTopic\(\s*'[\w]+'\s*\);?$/i.test((button.getAttribute("href") || "").trim())
                || /^Forum_CreateTopic\(\s*'[\w]+'\s*\);/i.test((button.getAttribute("onclick") || "").trim())));
        if (open) open.click();
        return "waiting";
    }
    const field = discussion
        ? [...(area?.querySelectorAll("textarea") || [])].find(visible)
        : [...document.querySelectorAll(".commentthread_area textarea.commentthread_textarea, .commentthread_area .commentthread_entry textarea, .commentthread_area textarea[id$='_textarea']")].find(visible);
    if (!field) return "waiting";
    if (field.value.trim() && field.value !== body) return "existing";
    if (field.maxLength >= 0 && body.length > field.maxLength) return "too_long";

    const set = (input, value) => {
        if (input.value === value) return;
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.dispatchEvent(new Event("change", { bubbles: true }));
    };
    if (discussion) {
        const title = [...area.querySelectorAll("input[type='text']")].find(visible);
        if (title && !title.value.trim()) {
            const firstLine = body.split(/\r?\n/).find(line => line.trim())?.trim() || "";
            set(title, firstLine.slice(0, title.maxLength > 0 ? title.maxLength : 80));
        }
    }
    set(field, body);
    field.focus();
    field.scrollIntoView({ block: "nearest" });
    return "filled";
})
