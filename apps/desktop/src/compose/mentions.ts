// Finds out whether the user speaks of an attachment, to ask about it if there is none.
//
// A question that is wrong most of the time is soon confirmed without reading it. So only what
// people write when they send a file counts, not every sentence with the word, and everything that
// speaks of the files of somebody else or of none is left out.

type Language = {
  /** Says that something is attached. */
  says: RegExp;
  /** The same clause speaks of something else. */
  unless: RegExp;
};

const CHINESE: Language = {
  says: new RegExp(
    [
      "附件",
      "附上(?!面|述)",
      "随信附|随函附|随邮件附|后附|附后",
      "(见|请看|参见|参考)附(图|表|档)",
      "附(图|表|档)(如下|供|中|里|为|是)",
      "附了|附带(了)?(文件|资料|表格|图片|照片|合同)",
    ].join("|"),
  ),
  unless: new RegExp(
    [
      // There is none, or there will not be one.
      "(没有?|无|無|未|别|勿|不(用|需要?|必|带|含|能|要|再|会|是|支持)?)[^，,、]{0,4}附",
      // Somebody else has sent it.
      "(你|您|贵方|对方|他|她|他们|客户)(们)?(的|发的|发来的?|寄来的?|给的|邮件(里|中)?的|上次的)[^，,、]{0,4}附件",
      "(收到|看到|看过|看完|看了|下载|打开|打不开)[^，,、]{0,8}附件",
      "附件[^，,、]{0,4}(已经?)?(收到|打不开|打开|看不到|看过|看完|丢失|不见|没有|呢|吗|功能|大小|格式)",
      "(之前|上次|昨天|上一封|前一封)[^，,、]{0,10}附件",
      "(补发|重发|再发|发)(一下|给我|我)[^，,、]{0,4}附件",
    ].join("|"),
  ),
};

const ENGLISH: Language = {
  says: new RegExp(
    [
      "\\b(i|we)('m| am|'re| are|'ve| have|'ll| will)?( \\w+)? attach(ed|ing)?\\b",
      "\\battached (is|are|you|please|herewith|to this|below|find)\\b",
      "\\b(is|are|see|find|check|review|as|the|please|also|sign) (\\w+ )?attached\\b",
      "^\\W*attached\\b",
      "\\battaching\\b",
      "\\b(in|see|find|check|open|review|to) the( \\w+)? attach(ment|ments|ed)\\b",
      "\\b(see|find|with|as an?|the following) attachments?\\b",
      "\\battachments?( \\w+)? (contains?|includes?|shows?|has|have|is|are|below)\\b",
      "\\battachments?:",
      "\\b(please find|find|i have|we have|i've|we've) enclosed\\b",
      "\\benclosed (is|are|please|you|find)\\b",
    ].join("|"),
    "i",
  ),
  unless: new RegExp(
    [
      "\\b(no|without|any|your|his|her|their|forgot(ten)? the) (\\w+ )?attachments?\\b",
      "\\b(not|never|can't|cannot|couldn't|didn't|don't|isn't|wasn't|won't|unable)\\b.{0,30}\\battach",
      "\\battach\\w*\\b.{0,20}\\b(you|he|she|they) (sent|attached|forwarded|mentioned|shared)\\b",
      "\\b(you|he|she|they)('ve| have|'d| had)? attached\\b",
      "\\b(got|received|opened|saw|thanks for|thank you for)\\b.{0,20}\\battach",
      "\\battached to (?!this|the (e-?mail|message|mail)|my)",
      "\\b(very|so|emotionally|strings|get|got|become|became) attached\\b",
      "\\battachments? (theory|styles?|parenting|sizes?|limits?)\\b",
      // It will come later.
      "\\b(will|to) (send|attach)\\b.{0,30}\\b(later|tomorrow|separately|soon)\\b",
    ].join("|"),
    "i",
  ),
};

const GERMAN: Language = {
  says: new RegExp(
    [
      "\\b(im|als) (\\S+ )?anhang\\b",
      "\\b(siehe|s\\.|vgl\\.|den|mit) anhang\\b",
      "\\banhang:",
      "\\bin (der|den) anlagen? (finde\\w*|sende|schicke|erhalten|erhältst|übersende|ist|sind|liegt)\\b",
      "\\b(finde\\w*|sende|schicke|erhalten|erhältst|übersende|siehe)\\b.{0,60}\\b(in der|als|siehe) anlage\\b",
      "\\banbei\\b",
      "\\b(ange|beige)(hängt|haengt|fügt|fuegt|legt)(e|en|er|es)?\\b",
      "\\b(hänge|haenge|hängen|füge|fuege|fügen|lege)\\b.{0,60}\\b(an|bei)\\b\\W*$",
    ].join("|"),
    "i",
  ),
  unless: new RegExp(
    [
      "\\b(kein(e|en|em)?|ohne|dein(e|en|em)?|ihr(e|en|em)?|euer|eure[nm]?) (\\S+ )?(anhang|anhänge|anlage)\\b",
      "\\b(nicht|nie)\\b.{0,30}(anhang|angehängt|beigefügt|anbei)",
      "(angehängt|beigefügt)\\w*\\b.{0,20}\\b(hast|haben sie|hattest|hatten sie|hat)\\b",
      "\\b(hast|hattest|haben sie|hatten sie) .{0,40}(angehängt|beigefügt)",
      "\\b(erhalten|bekommen|geöffnet|danke für|dank für)\\b.{0,20}\\banhang\\b.{0,10}$",
      "\\banhang\\b.{0,30}\\b(nicht öffnen|erhalten habe|bekommen habe)\\b",
    ].join("|"),
    "i",
  ),
};

const LANGUAGES = [CHINESE, ENGLISH, GERMAN];
/** A picture in the text is what these speak of. */
const PICTURES = /图|截屏|照片|\b(picture|photo|image|screenshot|bild|foto)s?\b|bilder/i;
/** What was put before the subject of the original. */
const ANSWERED = /^\s*(re|aw|fwd?|wg|sv|回复|答复|转发|回覆|轉寄)\s*(\[\d+\])?\s*[:：]/i;

function clauses(text: string): string[] {
  // Not at "z. B." or "v1.2", because a part of a sentence says less.
  return text.split(/[。！？；!?;\n]|\.(?=\s+\p{Lu}|\s*$)/u).map((part) => part.trim());
}

/**
 * The words of the user: without the signature, and without the message that is quoted, also if it was
 * put into the text.
 */
export function ownText(html: string): string {
  // Nothing in such a document is loaded or run.
  const { body } = new DOMParser().parseFromString(html, "text/html");
  for (const quote of body.querySelectorAll("blockquote, [data-signature]")) {
    quote.replaceWith("\n");
  }
  for (const line of body.querySelectorAll("p, br, li, h1, h2, h3, h4, tr, pre, div")) {
    line.append("\n");
    line.before("\n");
  }
  return body.textContent ?? "";
}

/** Whether the user promises a file. Only ask this if the message has none. */
export function mentionsAttachment(subject: string, html: string): boolean {
  const hasPicture = /<img\b/i.test(html);
  const own = ANSWERED.test(subject) ? "" : subject;
  return clauses(`${own}\n${ownText(html)}`).some((clause) => {
    if (hasPicture && PICTURES.test(clause)) {
      return false;
    }
    return LANGUAGES.some(({ says, unless }) => says.test(clause) && !unless.test(clause));
  });
}
