// The box for correcting a song's details, used by AlignLyrics and TunePlayer.

/**
 * Lets the person correct a song. `which` is `{ id, file }`; `current` is what shows now.
 * Resolves true once something changed.
 */
export async function editDetails({ el, call, toast }, which, current) {
  const query = new URLSearchParams(Object.entries(which).filter(([, v]) => v));
  const standing = await (await call(`/api/details?${query}`)).json();
  const fix = standing.details;
  const shown = {
    title: fix?.title ?? current.title ?? '',
    artists: fix?.artists ?? current.artists ?? '',
    album: fix?.album || current.album || '',
    year: fix?.year ?? current.year ?? '',
    explicit: Boolean(fix?.explicit ?? current.explicit),
  };
  return new Promise((resolve) => {
    let changed = false;
    const field = (label, value, props = {}) => {
      const box = el('input', { class: 'field', autocomplete: 'off', maxlength: 200, ...props });
      box.value = value;
      return [box, el('label', { class: 'detail' }, label, box)];
    };
    const [title, titleRow] = field('Title', shown.title, { required: true });
    const [artists, artistsRow] = field('Artists', shown.artists, { placeholder: 'Separate them with commas' });
    const [album, albumRow] = field('Album', shown.album);
    const [year, yearRow] = field('Year', shown.year, { inputmode: 'numeric', maxlength: 4, pattern: '[0-9]{4}' });
    const [picture, pictureRow] = field('New cover', '', { type: 'file', accept: 'image/jpeg,image/png,image/webp', maxlength: null });
    const check = (label, on) => {
      const box = el('input', { type: 'checkbox' });
      box.checked = on;
      return [box, el('label', { class: 'check' }, box, label)];
    };
    const [explicit, explicitRow] = check('Explicit', shown.explicit);
    const [plain, plainRow] = check('Go back to the original cover', false);

    const work = (button, job) => async () => {
      button.disabled = true;
      try {
        await job();
        changed = true;
        dialog.close();
      } catch (e) {
        toast(e.message);
        button.disabled = false;
      }
    };
    const save = el('m-button', { slot: 'actions', variant: 'filled' }, 'Save');
    save.addEventListener('click', work(save, async () => {
      if (!title.value.trim()) throw new Error('A song needs a title.');
      const number = year.value.trim();
      if (number && !/^\d{4}$/.test(number)) throw new Error('Give the year as four digits.');
      let cover = plain.checked ? null : fix?.cover ?? null;
      if (picture.files[0]) cover = (await (await call('/api/details/cover', { method: 'POST', body: picture.files[0] })).json()).cover;
      await call('/api/details', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({
        ...which,
        title: title.value,
        artists: artists.value,
        album: album.value,
        year: number ? Number(number) : null,
        cover,
        // Left alone unless the mark itself was changed.
        explicit: explicit.checked === shown.explicit ? fix?.explicit ?? null : explicit.checked,
      }) });
      toast('Saved for everyone here.');
    }));
    const undo = standing.can_undo && el('m-button', { slot: 'actions', variant: 'text' }, 'Undo last change');
    if (undo) undo.addEventListener('click', work(undo, async () => {
      await call(`/api/details?${query}`, { method: 'DELETE' });
      toast('Change undone.');
    }));

    const dialog = el('m-dialog', { headline: 'Edit song details' },
      el('p', {}, standing.by ? `Last changed by ${standing.by}. Everyone here sees your changes.` : 'Everyone here sees your changes. The audio file stays as it is.'),
      titleRow, artistsRow, albumRow, yearRow, pictureRow, fix?.cover ? plainRow : null, explicitRow,
      undo || null,
      el('m-button', { slot: 'actions', variant: 'text', onclick: () => dialog.close() }, 'Cancel'),
      save);
    dialog.addEventListener('close', () => { setTimeout(() => dialog.remove(), 400); resolve(changed); });
    document.body.append(dialog);
    requestAnimationFrame(() => dialog.show());
  });
}
