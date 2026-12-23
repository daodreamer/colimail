import { expect, test } from "vitest";

import { mentionsAttachment, ownText } from "./mentions";

const YES = [
  "请查收附件",
  "合同见附件。",
  "您要的资料在附件里，请看一下",
  "附件是本月的报表",
  "附上上周的会议记录",
  "随信附上发票",
  "你好，附件为最终版本，有问题随时联系",
  "数据请参见附表",
  "附件：报价单",
  "我把方案放在附件中了",
  "没问题，合同我放在附件里了",
  "Please find attached the report.",
  "I have attached the invoice",
  "I've attached two files",
  "I'm attaching the slides from today",
  "Attached is the contract.",
  "Attached: the invoice for May",
  "See the attached file for details",
  "The details are in the attachment",
  "Hi Bob, the signed contract is attached. Regards",
  "The attachment contains all numbers",
  "We attach our offer",
  "Please find enclosed our price list",
  "Enclosed is my application",
  "Im Anhang findest du die Rechnung",
  "Anbei die Unterlagen",
  "Den Vertrag habe ich angehängt",
  "Die Datei ist als Anhang beigefügt",
  "Siehe Anhang",
  "In der Anlage finden Sie unser Angebot",
  "Ich hänge die Liste an",
  "Die beigefügte Datei enthält alles",
];

const NO = [
  "你好，明天见",
  "你的附件我收到了",
  "附件打不开，能再发一次吗",
  "您发来的附件已经看过",
  "这封邮件没有附件",
  "不需要附件",
  "公司附近有一家餐厅",
  "上次的附件有错",
  "收到附件，谢谢",
  "麻烦发我一下附件",
  "附上面的意见",
  "Thanks for the attachment!",
  "I got the attachment, thanks",
  "I can't open the attached file",
  "There is no attachment in your mail",
  "Your attachment is broken",
  "The file you attached is empty",
  "I am very attached to this city",
  "The sensor is attached to the wall",
  "The attachment you sent is in the wrong format",
  "I will send the attachment tomorrow",
  "Without attachments, please",
  "attachment theory is interesting",
  "See you tomorrow",
  "Danke, deinen Anhang habe ich gelesen",
  "Ich konnte den Anhang nicht öffnen",
  "Die Mail kam ohne Anhang an",
  "Die Anlage in der Halle läuft wieder",
  "Du hast die Datei nicht angehängt",
  "Wir fangen morgen an",
];

test.each(YES)("asks: %s", (text) => {
  expect(mentionsAttachment("Hi", `<p>Hello,</p><p>${text}</p>`)).toBe(true);
  expect(mentionsAttachment(text, "<p></p>")).toBe(true);
});

test.each(NO)("does not ask: %s", (text) => {
  expect(mentionsAttachment("Hi", `<p>Hello,</p><p>${text}</p>`)).toBe(false);
  expect(mentionsAttachment(text, "<p></p>")).toBe(false);
});

test("what others wrote does not count", () => {
  const quote = "<blockquote><p>Please find attached the report.</p></blockquote>";
  expect(mentionsAttachment("Hi", `<p>Thanks</p>${quote}`)).toBe(false);
  expect(mentionsAttachment("Hi", `<p>请查收附件</p>${quote}`)).toBe(true);
  for (const subject of ["Re: Invoice attached", "回复：见附件", "AW: Rechnung im Anhang", "FW: 附件"]) {
    expect(mentionsAttachment(subject, "<p>OK</p>")).toBe(false);
  }
  expect(mentionsAttachment("Invoice attached to this mail", "")).toBe(true);
});

test("one sentence does not excuse another", () => {
  const html = "<p>Your attachment was empty. I have attached a new one.</p>";
  expect(mentionsAttachment("", html)).toBe(true);
  expect(mentionsAttachment("", "<p>你的附件我收到了。我的见附件。</p>")).toBe(true);
});

test("a picture in the text can be what is meant", () => {
  const picture = '<p><img src="cid:0123456789abcdef0123456789abcdef"></p>';
  expect(mentionsAttachment("", `<p>I have attached a screenshot</p>${picture}`)).toBe(false);
  expect(mentionsAttachment("", "<p>I have attached a screenshot</p>")).toBe(true);
  expect(mentionsAttachment("", `<p>I have attached the contract</p>${picture}`)).toBe(true);
});

test("words at the ends of lines stay apart", () => {
  expect(ownText("<p>a</p><p>b<br>c</p><ul><li><p>d</p></li></ul>").split(/\s+/).join(" ")).toBe(
    " a b c d ",
  );
});
