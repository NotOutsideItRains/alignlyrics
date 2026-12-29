// Stars out swear words in lyrics and their translations. The lists are part of the app, so
// nothing is sent anywhere. The languages with many endings are matched by rules here. The others
// match whole words only, from the list at
// https://github.com/LDNOOBW/List-of-Dirty-Naughty-Obscene-and-Otherwise-Bad-Words (CC BY 4.0),
// trimmed of words that are ordinary ones, here or in English.
import lists from './swears.json';

export const LANGUAGES = {
  en: 'English', pl: 'Polish', ro: 'Romanian', ar: 'Arabic', cs: 'Czech', da: 'Danish', nl: 'Dutch', fil: 'Filipino', fi: 'Finnish',
  fr: 'French', de: 'German', hi: 'Hindi', hu: 'Hungarian', it: 'Italian', no: 'Norwegian', fa: 'Persian', pt: 'Portuguese',
  ru: 'Russian', es: 'Spanish', sv: 'Swedish', tr: 'Turkish',
};

// Each must match a whole word, lower case.
const RULES = {
  en: [/.*fu+ck.*/, /.*shit(?!ake).*/, /.*bitch.*/, /.*cunt(?!horpe).*/, /.*n[i1]gg(a|er)s?/, /(dumb|jack)?ass(es|hole|holes)?/, /bastards?/,
    /whor(e|es|ing)/, /sluts?/, /slutty/, /dick(s|head|heads)?/, /cock(s|sucker|suckers)?/, /puss(y|ies)/, /fag(s|got|gots)?/],
  pl: [/.*kurw.*/, /.*kurew.*/, /.*skurwi.*/, /.*wkurw.*/,
    // jebać and everything built on it: zajebisty, wyjebane, pojeb, przejebane.
    /(za|wy|po|do|przy|od|roz|s|u|na|prze|w|z|pod|nad|o|nie|naj)*j[eę]b([aiąęnłoóyuek].*|cie|cy|my|ie|)/,
    /.*pierd[oaz].*/, /.*pierdu?ol.*/,
    /(za|wy|po|do|od|roz|s|u|na|prze|o|nie)*c?huj(|a|e|u|o|y|ę|ą|k.*|em|ek|ki|ów|om|ami|ach|ow.*|ni.*|ostw.*)/,
    /.*pi[zź]d.*/, /ciul(a|e|u|y|ę|ą|o|em|ów|om|ami|ach|ow.*|ato)?/, /cip(a|y|ie|ę|ą|o|om|ami|ach|ka|ki|kę|ką|ce|ek|kom|kami|kach|sko)/,
    /dup(a|y|ie|ę|ą|o|om|ami|ach|ek|ka|ki|ko|kę|ką|ków|kiem|kowi|kom|kami|kach|sko|ska|czy|czyć|eczka|eczki)/, /.*g[oó]wn.*/, /.*[sz]ra(ć|j|jcie|ł|ła|li|nie|ny|na|ne)/, /sra(m|sz|my|cie|ją|ka|czka|czki)/,
    /suk(a|i|o|ę|ą|om|ami|ach)/, /sukinsyn.*/, /dziwk.*/, /kutas.*/, /fiut(a|y|u|em|ek|ki|ka|ów|om|ami|ach|owi)?/],
  // Whole words and their endings only: cura, curat, muiat and pulover are ordinary words.
  ro: [/pul(a|ă|e|i|o|ii|ei|ele|elor|ica|icii|an|anul)?(?<!pul)/, /pizd.*/,
    /(ne|de|răs|ras)?fut(u|e|i|ut|uta|ută|uto|ute|uti|uți|ai|em|eti|eți|ati|ați|ui|and|ând)?/,
    /mui(e|ile|st|sta|stă|sti|ști|stule)/, /cur(u|ul|ului|uri|urile)?/, /c[aă]c[aă]t(u|ul|ului|uri)?/,
    /curv(a|ă|e|ei|elor|ar|ari|arie)/, /coai(e|ele|elor)/, /l[aă]b[aă]/, /labagi(u|ul|i|ii)/,
    /t[aâ]rf(a|ă|e|ei|elor)/, /bulangi(u|ul|i|ii)/, /g[aă]oaz(a|ă|e)/, /poponar(ul|i|ii)?/, /sloboz(ul)?/,
    /drac(u|ul|ului|i|ii|ilor)?/, /(ne)?bel(it|ită|ite|iti|iți|itu|itul|esc|ești|ește)/],
  es: [/put(a|as|o|os|ita|itas|azo|ada|adas|ón|ona)/, /mierd.*/, /jod(er|a|as|e|es|en|ido|ida|idos|idas|iendo|ete|éis)/, /coñ(o|os|azo)/,
    /cabr(ón|on|ona|ones|onas)/, /pendej.*/, /gilipoll.*/, /(hij[oa]|hijue)put.*/, /culos?/, /vergas?/, /ching(a|as|ar|ada|ado|ón|ona|ue|uen)/,
    /pollas?/, /mam[oó]n(es)?/, /maric(a|ón|on|ones)/, /zorras?/, /foll(ar|a|as|o|ando|ado|ada)/, /carajo/, /pinches?/],
  fr: [/putains?/, /putes?/, /merd(e|es|eux|euse|ique|ier)/, /conn(e|es|ard|ards|asse|asses|erie|eries)/, /encul.*/, /salop(e|es|erie|eries)/,
    /salauds?/, /niqu.*/, /couilles?/, /bordel/, /enfoirée?s?/, /fout(re|u|ue|us|ues)/, /chi(er|e|ant|ante|ants|otte|ottes)/, /branl.*/,
    /(pétasse|pouffiasse)s?/, /bais(e|é|ée)/, /fdp/, /ntm/],
  de: [/schei(ß|ss).*/, /(ge|ver|ab|an|durch)?fick(en|t|st|er|e|te|ten)?/, /verfickt.*/, /.*arsch(loch|löcher|gesicht|ficker)?/, /fotzen?/,
    /huren?/, /hurens(ohn|öhne).*/, /wichs.*/, /schlampen?/, /schwuchteln?/, /verpisst?/, /titten/, /muschi/, /pimmel/, /nutten?/, /missgeburt/],
  it: [/cazz.*/, /(vaf|af)?fanculo/, /stronz.*/, /merd(a|e|oso|osa|ata)/, /puttan.*/, /troi(a|e)/, /coglion.*/, /minchi(a|ata|ate|one|oni)/,
    /culo/, /figa/, /mignott(a|e)/, /zoccol(a|e)/, /(bocchin|pompin)(o|i|a|ara|are)/, /porcodio/, /scop(are|ata|ami|ate)/, /sborr.*/],
  pt: [/caralh.*/, /porras?/, /put(a|as|o|os|aria)/, /merdas?/, /fod(a|as|er|e|ido|ida|endo|i|eu)/, /fod[ae]se/, /fud(er|eu|endo|ido|ida)/,
    /b[uo]cetas?/, /cacete/, /bosta/, /viados?/, /arrombad.*/, /vadias?/, /cuz(ão|ao|ões)/],
  // Not basszus, the bass, nor faszén, which is charcoal.
  hu: [/(meg|el|ki|be|fel|le|oda|össze|szét|rá|át)?(bazmeg|bazd|baszd|baszik|baszni|baszta|baszt[ae][dm]|basszad|basszam|bassza|baszott|baszol|baszok|baszás).*/,
    /fasz(?!én).*/, /geci.*/, /pics[aá].*/, /kurv[aá].*/, /.*seggfej.*/, /segg(e|et|em|ed|be|ét|ek)?/,
    /szar(t|ok|os|ul|ság|házi|ozik|om|od|rakás)?/, /pöcs.*/, /pin(a|át|ád|ám)/, /punci(m|d)?/, /ribanc.*/, /köcsög.*/, /buzik?/, /csöcs.*/],
  fi: [/vit(tu|un|ut).*/, /paska.*/, /perkele.*/, /(kyrpä|kyrvä).*/, /perse(e|en|ttä|ellä|reikä)?/, /mulk(ku|un)/, /huora.*/, /kusipä.*/, /saatana.*/],
  ru: [/(на|по|о|а|ни)?ху(й|я|е|ё|и).*/, /.*пизд.*/, /бля(дь|ть|д.*)?/, /(за|вы|по|на|у|отъ|разъ|до|про)?[её]б(а|л|и|н|у).*/, /сук(а|и|у|ой)/],
};
const EXACT = Object.fromEntries(Object.entries(lists).map(([code, words]) => [code, new Set(words)]));

// Swears that can be nothing else, looked for whatever the lyrics seem to be, as one line or one
// word of another language is too little to tell it by.
const ANYWHERE = [/put(a|as|o|os)/, /mierda/, /pendej[oa]s?/, /cabr[oó]n(es)?/, /coño/, /joder/, /pin(át|ám|ád)/, /faszom/, /gilipollas/, /hijueputa/, /putain/, /merde/,
  /connard/, /enculée?/, /salope/, /schei(ß|ss)e/, /arschloch/, /cazzo/, /vaffanculo/, /stronzo/, /caralho/, /kur[wv](a|y|o|ą|ę)/, /bazmeg/,
  /blyat/, /orospu/, /siktir/, /vittu/, /jävla/];

/** Letters, with apostrophes inside them: the units that get matched. */
const WORD = /[\p{L}\p{M}]+(?:['’][\p{L}\p{M}]+)*/gu;
const plain = (word) => word.normalize('NFC').toLowerCase();

/** Whether a list of one of these languages has this word. */
function listed(word, langs) {
  // Cut short, as some rules take forever over a made-up word of many letters.
  const w = plain(word).slice(0, 40);
  const fits = (rule) => new RegExp(`^(?:${rule.source})$`, 'u').test(w);
  return ANYWHERE.some(fits) || langs.some((code) => EXACT[code]?.has(w) || RULES[code]?.some(fits));
}

/** The words of `texts` that the lists would star out, lower case, each once. */
export function swears(texts, langs) {
  return [...new Set(texts.flatMap((t) => t.match(WORD) ?? []).filter((w) => listed(w, langs)).map(plain))];
}

// Lyrics rarely say what they are written in, and often mix languages, so each is known by everyday
// words of its own, or letters few others have. Guessing one too many costs little: the lists
// hold nothing that is an ordinary word elsewhere. None of these is an English word.
const EVERYDAY = Object.fromEntries(Object.entries({
  // Without diacritics, as src/romanian.rs does it.
  ro: 'acum aici asta cand cine daca doar dragoste esti fara imi inca intr isi iti iubire iubit mai meu mereu mult foarte repede nimic nostru nu pentru poti stiu sunt tau toata unde vezi vreau vrei',
  es: 'pero porque estoy quiero tengo contigo nunca siempre corazón corazon ahora también tambien muy eres nada conmigo noche',
  fr: "je suis pas est avec pour mais toi moi c'est j'ai dans nous vous très jamais toujours",
  de: 'ich nicht und ist mein dein auch aber wenn ein eine mich dich wir immer',
  it: 'che sono non più gli perché sei della questo voglio tutto sempre anche',
  pt: 'não você meu minha uma com pra estou quero então muito coração',
  hu: 'nem hogy vagy egy meg csak már nekem neked nincs vagyok szeretlek szeretem igen itt jobban nagyon vagyunk kell amíg',
  nl: 'ik niet een het mijn jij wij maar ook zijn geen',
  sv: 'jag inte och det är mig dig vill',
  no: 'jeg ikke og det er meg deg vil',
  da: 'jeg ikke og det er mig dig vil',
  fi: 'minä sinä että kun niin vain mutta olen olet mun',
  cs: 'jsem jsi není když protože jako jenom',
  pl: 'się sie jest mnie tylko bardzo jestem przez wszystko nigdy jeszcze',
  tr: 'bir ben sen bu için gibi ama yok değil beni seni',
  fil: 'ako ikaw ang mga ko mo hindi kasi lang',
  hi: 'hai nahi mera tera kya tum pyaar dil mein',
}).map(([code, words]) => [code, new Set(words.split(' '))]));
const LETTERS = { ro: /[ășț]/i, pl: /[łżźśćńę]/i, es: /[ñ¿¡]/i, de: /ß/i, hu: /[őű]/i, cs: /[řůě]/i, tr: /[ğı]/, pt: /[ãõ]/i,
  ru: /[\u0400-\u04ff]/, ar: /[\u0600-\u06ff]/, fa: /[پچژگ]/ };

/** The languages `text` looks to have something of. */
function written(text) {
  const words = new Set((text.match(WORD) ?? []).map((w) => plain(w).replace('’', "'")));
  // Romanian is compared without its diacritics, the others as they are written.
  const bare = new Set([...words].map((w) => w.normalize('NFD').replace(/\p{M}/gu, '')));
  return Object.keys(LANGUAGES).filter((code) => LETTERS[code]?.test(text)
    || [...(EVERYDAY[code] ?? [])].filter((w) => (code === 'ro' ? bare : words).has(w)).length >= 3);
}

/** The swear lists for some lyrics: English, what they look to be written in, and any others named. */
export function listsFor(text, more = []) {
  const base = (code) => code.split('-')[0].toLowerCase();
  const said = base(/<tt[^>]*\sxml:lang="([^"]+)"/.exec(text)?.[1] ?? '');
  // The words of a TTML without its markup: syllables join up again, lines stay apart.
  const words = text.replace(/<\/p>/g, '\n').replace(/<[^>]*>/g, '');
  return [...new Set(['en', ...written(words), said, ...more.map((code) => base(code ?? ''))])].filter((code) => LANGUAGES[code]);
}

/** f**k: the first and last letter stay. The length stays too, so the timing of the letters holds. */
const stars = (word) => word.length < 3 ? '*'.repeat(word.length) : word[0] + '*'.repeat(word.length - 2) + word.at(-1);

export function mask(text, words) {
  return text.replace(WORD, (w) => (words.has(plain(w)) ? stars(w) : w));
}

/**
 * The same over a whole TTML. A word is often cut into timed syllables, each in its own element,
 * so each run of text is put together first and the stars are handed back to the pieces.
 */
export function maskTtml(ttml, words) {
  if (!words.size) return ttml;
  const doc = new DOMParser().parseFromString(ttml, 'application/xml');
  let pieces = [];
  const flush = () => {
    const whole = pieces.map((n) => n.data).join('');
    const masked = mask(whole, words);
    let at = 0;
    if (masked !== whole) for (const n of pieces) { const size = n.data.length; n.data = masked.slice(at, at + size); at += size; }
    pieces = [];
  };
  const walk = (node) => {
    for (const child of node.childNodes) {
      if (child.nodeType === 3) pieces.push(child);
      else if (child.nodeType === 1) {
        // Backing vocals and translations are their own text, even with no space before them.
        const apart = child.localName === 'br' || [...child.attributes].some((a) => a.localName === 'role');
        if (apart) flush();
        walk(child);
        if (apart) flush();
      }
    }
  };
  for (const node of doc.querySelectorAll('p, translation > text, transliteration > text')) { walk(node); flush(); }
  return new XMLSerializer().serializeToString(doc);
}
