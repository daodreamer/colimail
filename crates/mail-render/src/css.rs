//! Keeps the harmless part of the CSS in a message. Everything is taken apart into tokens and
//! written again, so that escapes and odd syntax cannot hide an address from us that a browser
//! would still find.

use std::{cell::Cell, fmt::Write as _};

use cssparser::{
    AtRuleParser, CowRcStr, DeclarationParser, ParseError, Parser, ParserState,
    QualifiedRuleParser, RuleBodyItemParser, RuleBodyParser, StyleSheetParser, ToCss, Token,
    parse_important, serialize_identifier, serialize_string,
};

type Outcome<T> = Result<T, ParseError<()>>;

/// Decides what an address in the CSS becomes. For `None`, there is no picture, but what else the
/// declaration says stays: a text can be unreadable without the colour behind it.
pub(crate) type Rewrite<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Only these at-rules are kept. `@import` and `@font-face` load files.
const AT_RULES: &[&str] = &[
    "media",
    "supports",
    "layer",
    "container",
    "keyframes",
    "-webkit-keyframes",
];
/// These take addresses as plain strings, or run code in old browsers.
const FUNCTIONS: &[&str] = &[
    "image-set",
    "-webkit-image-set",
    "image",
    "src",
    "element",
    "paint",
    "expression",
];
const PROPERTIES: &[&str] = &["behavior", "-moz-binding"];

/// Cleans the content of a `<style>` element.
pub(crate) fn stylesheet(css: &str, rewrite: Rewrite<'_>) -> String {
    let mut input = Parser::new(css);
    let mut cleaner = Cleaner { rewrite };
    let rules = StyleSheetParser::new(&mut input, &mut cleaner);
    finish(rules.flatten().collect())
}

/// Cleans the content of a `style` attribute.
pub(crate) fn declarations(css: &str, rewrite: Rewrite<'_>) -> String {
    let mut input = Parser::new(css);
    let mut cleaner = Cleaner { rewrite };
    finish(block(&mut input, &mut cleaner))
}

/// Nothing may end the `<style>` element early. The backslash does not change what CSS reads.
fn finish(css: String) -> String {
    css.replace("</", "<\\/")
}

struct Cleaner<'a> {
    rewrite: Rewrite<'a>,
}

fn block(input: &mut Parser<'_>, cleaner: &mut Cleaner<'_>) -> String {
    RuleBodyParser::new(input, cleaner).flatten().collect()
}

fn refuse<T>() -> Outcome<T> {
    Err(ParseError::custom(()))
}

fn is_one_of(name: &str, list: &[&str]) -> bool {
    list.iter().any(|item| name.eq_ignore_ascii_case(item))
}

/// Copies the tokens that are left. Fails if there is one that must not be kept.
fn copy(input: &mut Parser<'_>, rewrite: Rewrite<'_>, out: &mut String) -> Outcome<()> {
    while let Ok(token) = input.next_including_whitespace_and_comments() {
        let token = token.clone();
        let close = match &token {
            Token::UnquotedUrl(address) => {
                url(address, rewrite, out)?;
                continue;
            }
            Token::Function(name) if name.eq_ignore_ascii_case("url") => {
                let address = input.parse_nested_block(|input| {
                    let address = input.expect_string_cloned()?;
                    input.expect_exhausted()?;
                    Ok::<_, ParseError<()>>(address)
                })?;
                url(&address, rewrite, out)?;
                continue;
            }
            Token::Function(name) if is_one_of(name, FUNCTIONS) => return refuse(),
            Token::Comment(_) => {
                // It still separates the tokens around it.
                out.push_str("/**/");
                continue;
            }
            token if token.is_parse_error() => return refuse(),
            Token::Function(_) | Token::ParenthesisBlock => ")",
            Token::SquareBracketBlock => "]",
            Token::CurlyBracketBlock => "}",
            _ => "",
        };
        let _ = token.to_css(out);
        if !close.is_empty() {
            input.parse_nested_block(|input| copy(input, rewrite, out))?;
            out.push_str(close);
        }
    }
    Ok(())
}

fn url(address: &str, rewrite: Rewrite<'_>, out: &mut String) -> Outcome<()> {
    let Some(address) = rewrite(address) else {
        out.push_str("none");
        return Ok(());
    };
    out.push_str("url(");
    let _ = serialize_string(&address, out);
    out.push(')');
    Ok(())
}

/// Conditions and selectors have no use for addresses.
fn prelude(input: &mut Parser<'_>) -> Outcome<String> {
    let has_address = Cell::new(false);
    let mut out = String::new();
    let refused = |_: &str| {
        has_address.set(true);
        None
    };
    copy(input, &refused, &mut out)?;
    if has_address.get() { refuse() } else { Ok(out) }
}

impl<'i> DeclarationParser<'i> for Cleaner<'_> {
    type Declaration = String;
    type Error = ();

    fn parse_value(
        &mut self,
        name: CowRcStr<'i>,
        input: &mut Parser<'i>,
        _: &ParserState,
    ) -> Outcome<String> {
        if is_one_of(&name, PROPERTIES) {
            return refuse();
        }
        if name.eq_ignore_ascii_case("position") {
            // Covering what the reader scrolls to is only good for deception.
            let value = input.expect_ident_cloned()?;
            if is_one_of(&value, &["fixed", "sticky", "-webkit-sticky"]) {
                return refuse();
            }
            let important = input.try_parse(parse_important).is_ok();
            input.expect_exhausted()?;
            let mut out = String::from("position:");
            let _ = serialize_identifier(&value, &mut out);
            out.push_str(if important { "!important;" } else { ";" });
            return Ok(out);
        }
        let mut out = String::new();
        let _ = serialize_identifier(&name, &mut out);
        out.push(':');
        copy(input, self.rewrite, &mut out)?;
        out.push(';');
        Ok(out)
    }
}

impl<'i> QualifiedRuleParser<'i> for Cleaner<'_> {
    type Prelude = String;
    type QualifiedRule = String;
    type Error = ();

    fn parse_prelude(&mut self, input: &mut Parser<'i>) -> Outcome<String> {
        prelude(input)
    }

    fn parse_block(
        &mut self,
        selector: String,
        _: &ParserState,
        input: &mut Parser<'i>,
    ) -> Outcome<String> {
        Ok(format!("{selector}{{{}}}\n", block(input, self)))
    }
}

impl<'i> AtRuleParser<'i> for Cleaner<'_> {
    type Prelude = String;
    type AtRule = String;
    type Error = ();

    fn parse_prelude(&mut self, name: CowRcStr<'i>, input: &mut Parser<'i>) -> Outcome<String> {
        if !is_one_of(&name, AT_RULES) {
            return refuse();
        }
        let mut out = String::new();
        let _ = write!(out, "@{}", name.to_ascii_lowercase());
        out.push_str(&prelude(input)?);
        Ok(out)
    }

    fn parse_block(
        &mut self,
        start: String,
        _: &ParserState,
        input: &mut Parser<'i>,
    ) -> Outcome<String> {
        Ok(format!("{start}{{{}}}\n", block(input, self)))
    }
}

impl RuleBodyItemParser<'_, String, ()> for Cleaner<'_> {
    fn parse_declarations(&self) -> bool {
        true
    }

    fn parse_qualified(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(css: &str) -> String {
        stylesheet(css, &|address| {
            address.starts_with("ok:").then(|| "/new\"".to_owned())
        })
    }

    #[test]
    fn harmless_css_survives() {
        for css in [
            "p.a > b:hover{color:#F00;}\n",
            "@media only screen and (max-width:480px){.col{display:block!important;}\n}\n",
            "@media (width < 600px){a{color:red;}\n}\n",
            "@keyframes x{from{opacity:0;}\n50%{opacity:0.5;}\n}\n",
            "a[href^=\"x\"]::before{content:\"\\\"\";width:calc(100% - (2px*3));}\n",
            "p{--own:1px;margin:var(--own) -1px;position:absolute;}\n",
            // Nested rules
            "p{color:red;b{color:blue;}\n}\n",
        ] {
            assert_eq!(clean(css), css);
        }
        assert_eq!(clean("<!-- p{color:red} -->"), "p{color:red;}\n");
        assert_eq!(
            declarations("color:red;top:0", &|_| None),
            "color:red;top:0;"
        );
    }

    #[test]
    fn addresses_are_rewritten_or_removed() {
        assert_eq!(
            clean("p{background:url(ok:1) no-repeat,URL( 'ok:2' )}"),
            "p{background:url(\"/new\\\"\") no-repeat,url(\"/new\\\"\");}\n"
        );
        for css in [
            "p{background:url(https://x) #ddd}",
            r"p{background:u\72l(https://x) #ddd}",
            r"p{background:u\72 l('https://x') #ddd}",
        ] {
            assert_eq!(clean(css), "p{background:none #ddd;}\n", "{css}");
        }
        for css in [
            "p{background:image-set('https://x' 1x)}",
            "p{background:-WEBKIT-image-set(url(ok:1) 1x)}",
            "p{background:src('https://x')}",
            "p{background:url(ok:1 bad'(}",
            "p{background:url('ok:1' foo)}",
            "p{color:'unclosed\n}",
            "p{behavior:url(ok:1)}",
            "p{width:expression(alert(1))}",
            "p{position:fixed}",
            r"p{posi\74ion:FIXED !important}",
            "p{position:var(--x)}",
        ] {
            let result = clean(css);
            assert!(result.is_empty() || result == "p{}\n", "{css} -> {result}");
        }
        for css in [
            "@import 'https://x';",
            "@import url(https://x);",
            r"@imp\6frt 'https://x';",
            "@font-face{src:url(ok:1)}",
            "@namespace x url(https://x);",
            "@supports (background:url(https://x)){p{color:red}}",
        ] {
            assert_eq!(clean(css), "", "{css}");
        }
        // What follows a removed rule is still there.
        assert_eq!(clean("@import 'https://x';p{color:red}"), "p{color:red;}\n");
    }

    #[test]
    fn the_style_element_cannot_be_ended() {
        let result = clean("p{content:'</style><img src=x>'}");
        assert!(result.contains("img") && !result.contains("</"), "{result}");
    }

    #[test]
    fn deep_nesting_does_no_harm() {
        for part in ["@media x{", "a{", "(", "[", "p{color:f("] {
            clean(&part.repeat(5_000));
            clean(&format!("p{{color:{}", part.repeat(5_000)));
        }
    }
}
