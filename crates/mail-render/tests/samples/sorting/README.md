# Messages for sorting

Whole messages that the rules for telling advertising from other mail are written and checked with.
All of them are made up. `tests/sorting_samples.rs` checks most of what is said here,
and `tests/sorting.rs` checks the rules.

## What belongs where

| Directory | What it holds |
| --- | --- |
| `transaction/` | What the recipient would miss if it were hidden: orders, payments, invoices, bills, statements, refunds, reminders to pay for something already ordered, deliveries, bookings, tickets, appointments, renewals, sign-in codes and links, security notices, password resets |
| `promotion/` | Campaigns that want to sell something: sales, coupons, new products, loyalty points about to expire, courses and events with something to sell, price drops, and reminders to buy what was left in a shopping cart |
| `other/` | Everything else: personal and work mail, mailing lists, forums, notifications from code hosting and social networks, newsletters with articles, surveys, changed terms |

A message with both sides counts by what the recipient would miss. A dispatch note with a coupon and a
bill with an offer are `transaction`. A message that is hard to place stays out of the library.

Each directory has two sets:

- `tuning/` is for writing the rules. Read it, and add to it.
- `holdout/` only shows whether the rules work on messages that nobody had in mind when writing them.
  **Do not open these files while working on the rules**, and do not quote or describe them anywhere.
  Look only at the names of the files that were sorted wrongly. When one fails, add a new message
  of the same sort to `tuning/`, written without looking, and improve the rules with that.

About a third of the library is in `holdout/`. The two sets share no senders.

## Names

`<language>-<what it is>-<number>.eml`, for example `de-invoice-01.eml`. The language is the
two-letter code, because results are counted by it. The name of a message that is easily mistaken for
another kind contains `tricky`, for example `zh-tricky-cart-01.eml`. Those with `mixed` belong
together: one address of a shop sends all of them, both advertising and what the recipient would
miss, and some of the latter use no words that the rules know.

## Adding a message

1. Write a whole message as a server would deliver it, with `From`, `To`, `Subject`, `Date` and a
   `Message-ID` of its own. UTF-8 with `Content-Transfer-Encoding: 8bit` is the easiest to write.
2. Make it differ from the others in more than names: in wording, layout, structure, encoding, and in
   whether it has a plain text version, `List-Unsubscribe` or schema.org data.
3. Invent everything: people, companies, products, places and numbers. Do not use real brands, and
   never start from a message that somebody received.
   - Every host ends with `.example`. Only `schema.org` and `www.w3.org` may appear as names of
     vocabularies.
   - IP addresses are from `192.0.2.0/24`, `198.51.100.0/24`, `203.0.113.0/24` or private networks.
   - Telephone numbers are from ranges reserved for fiction, or masked such as `138****0000`. Card
     and account numbers end with `0000`.
4. End lines with CRLF. Git keeps the files as they are, so your editor has to save them that way:
   `sed -i 's/\r*$/\r/' <file>` fixes one with GNU sed.
5. Run `cargo test -p mail-render --test sorting_samples --test sorting`. The second one sorts all
   messages and, with `-- --nocapture`, prints how many were recognized, by language.

## Text from Shopware

These messages in `transaction/tuning/` use the wording, and some of them the markup, of the email
templates of [Shopware](https://github.com/shopware/shopware) 6.7.17.1 (commit
`a565bdd7fc411cbd4df9f503b0fbeeb5f9a4aafb`, directory `src/Core/Migration/Fixtures/mails/`), filled in
with made-up orders:

- `en-order-01`, `en-paid-01`, `en-shipped-01`, `en-invoice-01`, `en-refund-01`, `en-cancelled-01`,
  `en-return-01`, `en-download-01`, `en-password-01`, `en-password-02`, `en-payment-failed-01`,
  `en-tricky-payment-reminder-01`
- `de-order-01`, `de-paid-01`, `de-shipped-01`, `de-invoice-01`, `de-refund-01`, `de-password-01`,
  `de-payment-method-01`, `de-tricky-payment-reminder-01`

Their license:

```text
Copyright 2019 shopware AG

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO
THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
```
