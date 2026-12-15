({action, group, owner, message, status}) => {
  const norm = text => (text || '').trim().replace(/\s+/g, ' ');
  const visible = element => !!element && element.getClientRects().length > 0
    && getComputedStyle(element).visibility === 'visible';
  const all = (selector, scope = document) => [...scope.querySelectorAll(selector)].filter(visible);
  const name = element => norm(element.getAttribute('aria-label') || element.innerText || element.value);
  const pick = (selector, pattern, scope = document) => all(selector, scope).find(element => pattern.test(name(element)));
  const click = element => {
    if (!element || element.matches('[disabled], [aria-disabled="true"]')) return false;
    element.click();
    return true;
  };
  const host = /^(?:www\.|m\.)?facebook\.com$/i;
  const path = location.pathname.toLowerCase().replace(/\/+$/, '');
  if (location.protocol !== 'https:' || !host.test(location.hostname)
      || (path !== group && !path.startsWith(group + '/'))) return null;
  const buttons = 'button,[role="button"],input[type="submit"]';
  const navigation = buttons + ',a[href],[role="tab"],[role="menuitem"]';
  const composer = all('[role="dialog"]').find(card =>
    /^(?:create (?:a )?post|создание публикации|создать публикацию)$/i.test(norm(card.getAttribute('aria-label')))
    || pick('h1,h2,h3,[role="heading"],span', /^(?:create (?:a )?post|создание публикации|создать публикацию)$/i, card));
  const cardMessage = card => card.querySelector('[data-ad-preview="message"],[data-ad-rendering-role="story_message"]') || card;
  const contains = card => {
    const content = cardMessage(card);
    let search = ' ' + norm(message) + ' ';
    const text = ' ' + norm(content.innerText) + ' ';
    if (search === '  ') return false;
    if (text.includes(search)) return true;
    for (const link of content.querySelectorAll('a[href]')) {
      const url = new URL(link.href);
      const target = url.hostname.endsWith('.facebook.com') && url.pathname === '/l.php'
        ? url.searchParams.get('u') : url.href;
      const label = norm(link.innerText);
      if (target && label) search = search.replace(' ' + target + ' ', ' ' + label + ' ');
    }
    return text.includes(search);
  };
  const postId = link => {
    const url = new URL(link.href);
    if (!host.test(url.hostname) || !url.pathname.toLowerCase().startsWith(group + '/')) return '';
    return url.pathname.match(/\/(?:posts|permalink)\/(\d+|pfbid[a-z0-9]+)\/?$/i)?.[1] || '';
  };
  const author = link => {
    const url = new URL(link.href);
    if (!host.test(url.hostname)) return '';
    return url.pathname.match(/\/user\/(\d+)\/?$/)?.[1]
      || (url.pathname === '/profile.php' ? url.searchParams.get('id') : '');
  };
  const isOwner = card => all('h2 a,h3 a,[role="heading"] a', card).some(link => author(link) === owner);
  const notice = () => {
    for (const node of all('[role="alert"],[role="status"]')) {
      const text = name(node).replace(/\s+(?:view post|посмотреть публикацию)$/i, '').replace(/[.!]$/, '');
      if (/^(?:your post (?:was published|was shared|has been published|is now published)|post (?:published|shared)|(?:ваша )?публикация опубликована|ваш пост опубликован)$/i.test(text)) return 'published';
      if (/^(?:your post (?:is (?:pending|awaiting) (?:admin )?approval|(?:was|has been) (?:submitted|sent) (?:to (?:the )?admins )?for approval|(?:was|has been) submitted for review|will be visible once approved)|post (?:submitted for approval|pending (?:admin )?approval)|(?:ваша )?публикация (?:отправлена на (?:одобрение|проверку|модерацию)|ожидает (?:одобрения|подтверждения)(?: администратора)?)|ваш пост ожидает одобрения)$/i.test(text)) return 'moderation';
      if (/^(?:your post (?:was|has been) (?:declined|rejected)|post (?:declined|rejected)|(?:ваша )?публикация отклонена|ваш пост отклон[её]н)$/i.test(text)) return 'declined';
      if (/^(?:couldn.t publish (?:your|this) post|your post couldn.t be published|you can.t post right now|не удалось опубликовать (?:публикацию|пост)|сейчас вы не можете публиковать записи)/i.test(text)) return 'failed';
    }
    return '';
  };
  const tabs = {
    published: /^(?:published|опубликованные|опубликовано)(?:\s*\(?\d+\)?)?$/i,
    moderation: /^(?:pending(?: (?:admin )?approval| posts)?|на рассмотрении|на модерации|на проверке|ожидают одобрения|ожидающие одобрения)(?:\s*\(?\d+\)?)?$/i,
    declined: /^(?:declined|rejected|отклонённые|отклоненные)(?:\s*\(?\d+\)?)?$/i,
    removed: /^(?:removed|удалённые|удаленные)(?:\s*\(?\d+\)?)?$/i,
  };
  const activity = /^(?:your content|my content|ваш контент|мой контент|ваши публикации|мои публикации)$/i;
  const fileMarker = 'data-cs2-upload';
  switch (action) {
    case 'ready': return document.readyState !== 'loading' && !!document.querySelector('[role="main"],main');
    case 'activity': return click(pick(navigation, activity));
    case 'menu': return click(pick(buttons, /^(?:group (?:menu|options)|more group options|параметры группы|меню группы)$/i))
      || click(pick('[role="main"] button,[role="main"] [role="button"]', /^(?:more(?: options)?|ещё|еще)$/i));
    case 'tab': return click(pick(navigation, tabs[status]));
    case 'rows': {
      const tab = pick(navigation, tabs[status]);
      if (!tab?.matches('[aria-selected="true"],[aria-current="page"],[aria-pressed="true"]')) return null;
      const panel = tab.getAttribute('aria-controls') ? document.getElementById(tab.getAttribute('aria-controls'))
        : all('[role="tabpanel"]')[0];
      if (!visible(panel)) return null;
      const cards = all('article,[role="article"]', panel);
      if (!cards.length && !/no (?:posts|content)|нет публикаций|публикаций нет/i.test(panel.innerText)) return null;
      const firstLine = norm(message.split('\n')[0]);
      for (const card of cards) {
        if (firstLine && norm(card.innerText).includes(firstLine)) {
          click(pick(navigation, /^(?:see more|показать ещё|показать еще)$/i, card));
        }
      }
      return cards.filter(contains).map(card => card.getAttribute('data-post-id')
        || all('a[href]', card).map(postId).find(Boolean) || '');
    }
    case 'feed': {
      const ids = new Set();
      for (const link of all('a[href*="/posts/"],a[href*="/permalink/"]')) {
        const card = link.closest('article,[role="article"]');
        const id = postId(link);
        if (id && card && owner && isOwner(card) && contains(card)) ids.add(id);
      }
      return [...ids];
    }
    case 'start': {
      if (composer) return true;
      const pattern = /^(?:write something|create (?:a )?post|напишите что-нибудь|напишите что-то|создать публикацию)[.…]*$/i;
      return click(pick(buttons, pattern)) || click(pick('span', pattern)?.closest(buttons));
    }
    case 'edit': {
      if (!composer) return false;
      const editors = all('[contenteditable="true"],textarea', composer);
      if (editors.length !== 1) return false;
      editors[0].focus();
      return document.activeElement === editors[0];
    }
    case 'photo': return composer && click(pick(buttons, /^(?:photo\/video|фото\/видео)$/i, composer));
    case 'file': {
      if (!composer) return false;
      const inputs = [...composer.querySelectorAll('input[type="file"]')];
      const images = inputs.filter(input => /image/i.test(input.accept));
      const input = images.length === 1 ? images[0] : inputs.length === 1 ? inputs[0] : null;
      if (!input) return false;
      input.setAttribute(fileMarker, 'true');
      return true;
    }
    case 'submit-ready': {
      if (!composer || notice()) return false;
      const editor = all('[contenteditable="true"],textarea', composer)[0];
      const button = pick(buttons, /^(?:post|опубликовать)$/i, composer);
      return norm(editor?.value || editor?.innerText) === norm(message)
        && !!button && !button.matches('[disabled],[aria-disabled="true"]');
    }
    case 'submit': return composer && !notice()
      && norm(all('[contenteditable="true"],textarea', composer)[0]?.innerText
         || all('textarea', composer)[0]?.value) === norm(message)
      && click(pick(buttons, /^(?:post|опубликовать)$/i, composer));
    case 'notice': return notice();
  }
}
