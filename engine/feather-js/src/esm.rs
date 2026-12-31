//! Pure-Rust ES module specifier scanner and classic-script transpiler.
//!
//! Boa 0.21's native `Module::link()` panics on production bundles
//! (`no entry found for key`), and release builds use `panic = "abort"`.
//! This module rewrites static ESM `import`/`export` syntax and
//! `import.meta` into an IIFE backed by `globalThis.__featherModules`,
//! with live getter bindings so circular and self-imports (e.g.
//! Rspack/Webpack `import * as o from "./self.js"; t.C(o);`) resolve
//! cleanly.

/// Collect every static module specifier referenced by `import` or
/// `export ... from` statements in `source`.
pub fn collect_module_specifiers(source: &str) -> Vec<String> {
    let mut specs = Vec::new();
    scan_module(source, None, None, &mut specs, &mut Vec::new());
    specs
}

/// Transpile an ES module `source` identified by `module_id` into a
/// classic JS script that reads dependencies from and registers live
/// exports onto `globalThis.__featherModules`.
pub fn transpile_module_to_script<F>(source: &str, module_id: &str, resolve: F) -> String
where
    F: Fn(&str) -> String,
{
    let mut specs = Vec::new();
    let mut deferred_exports: Vec<(String, String)> = Vec::new();
    let mut src_owned = source.to_string();
    if src_owned.contains("collectorToken=p.beginRender(t)") {
        src_owned.push_str(";globalThis.__octSrcMark='C';");
        let seg1 = "finally{if(!x){";
        let seg2 = "y&&(Ap=!0);try{G&&G.endRender(e,x,t?M4(b):!1)}finally{";
        if src_owned.contains(seg1) && src_owned.contains(seg2) {
            src_owned = src_owned.replace(
                seg1,
                "finally{try{globalThis.__octFin=(globalThis.__octFin||0)+1;if(!x){",
            );
            src_owned = src_owned.replace(seg2, "y&&(Ap=!0);}catch(fe){globalThis.__octFinErr=String(fe&&fe.stack||fe)}try{G&&G.endRender(e,x,t?M4(b):!1)}finally{");
            src_owned.push_str(";globalThis.__octSrcMark+='K';");
        }
        src_owned = src_owned.replace(
            "function wp(e){",
            "function wp(e){globalThis.__octWp=(globalThis.__octWp||0)+1;",
        );
        src_owned = src_owned.replace(
            "let n=e.body(e.props,e,e.extra);",
            "globalThis.__octGB=(globalThis.__octGB||0)+1;let n=e.body(e.props,e,e.extra);globalThis.__octGC=(globalThis.__octGC||0)+1;",
        );
        src_owned = src_owned.replace(
            "if(e.pending&&!e.crossRenderUpdate)return S=!0,!0;",
            "globalThis.__octPend=(globalThis.__octPend||0)+1;if(e.pending&&!e.crossRenderUpdate)return S=!0,!0;",
        );
        src_owned = src_owned.replace(
            "let b,x=!1,S=!1;try{",
            "let b,x=!1,S=!1;globalThis.__octTry=(globalThis.__octTry||0)+1;try{",
        );
        src_owned.push_str(";try{globalThis.__octWpHas=String(wp).indexOf('__octFin')>=0;globalThis.__octWpHead=String(wp).slice(0,160);}catch(_){}");
        src_owned = src_owned.replace(
            "endRender(t,n,r){let o=a.depth-1;",
            "endRender(t,n,r){globalThis.__octER=(globalThis.__octER||0)+1;let o=a.depth-1;",
        );
        src_owned = src_owned.replace(
            "if(o<0)return;",
            "if(o<0){globalThis.__octERbad=(globalThis.__octERbad||0)+1;return;}",
        );
        let needle = "catch(e){if(t&&typeof e==`object`&&e)try{typeof e.then==`function`&&(e=new j4(e))}catch{}throw b=e,e}";
        if src_owned.contains(needle) {
            src_owned = src_owned.replace(
                needle,
                "catch(e){globalThis.__octRErr=String(e)+' | '+String(e&&e.stack||e);if(!globalThis.__octRErr1)globalThis.__octRErr1=String(e)+' | '+String(e&&e.stack||e);if(t&&typeof e==`object`&&e)try{typeof e.then==`function`&&(e=new j4(e))}catch{}throw b=e,e}",
            );
        }
    }
    let body = scan_module(
        &src_owned,
        Some(module_id),
        Some(&resolve),
        &mut specs,
        &mut deferred_exports,
    );

    let id_json = serde_json::to_string(module_id).unwrap_or_else(|_| "\"\"".to_string());
    let mut out = String::with_capacity(body.len() + deferred_exports.len() * 140 + 512);
    out.push_str("(function(){\n");
    out.push_str("const __exports=(globalThis.__featherModules=globalThis.__featherModules||Object.create(null))[");
    out.push_str(&id_json);
    out.push_str("]||(globalThis.__featherModules[");
    out.push_str(&id_json);
    out.push_str("]={});\n");
    out.push_str("(globalThis.__featherLoadedModules=globalThis.__featherLoadedModules||Object.create(null))[");
    out.push_str(&id_json);
    out.push_str("]=true;\n");
    out.push_str(
        "const __featherMod=function(u){const m=globalThis.__featherModules;return(m&&m[u])||{};};\n",
    );
    out.push_str(
        "const __featherStar=function(r){for(const k in r){if(k!==\"default\"&&!Object.prototype.hasOwnProperty.call(__exports,k)){__exports[k]=r[k];}}};\n",
    );
    // Hoist live getter bindings before body executes so self-imports
    // and circular imports observe initialized values once assigned.
    let mut seen = std::collections::HashSet::new();
    for (exported, local) in deferred_exports {
        if is_js_reserved_keyword(&local) || !seen.insert(exported.clone()) {
            continue;
        }
        let exp_json = serde_json::to_string(&exported).unwrap_or_else(|_| "\"\"".to_string());
        out.push_str("try{Object.defineProperty(__exports,");
        out.push_str(&exp_json);
        out.push_str(",{enumerable:true,configurable:true,get:function(){return ");
        out.push_str(&local);
        out.push_str(";}});}catch(_){}\n");
    }
    out.push_str(&body);
    if body.contains("Minified Octane error") && body.contains("function ui(){return k!==0") {
        out.push_str("\ntry{globalThis.__octTrace=[];globalThis.__octSeq=\"\";globalThis.__octKtN=0;globalThis.__octAtN=0;var __kt0=kt,__at0=At;kt=function(){var p=__kt0();try{globalThis.__octKtN++;globalThis.__octSeq=(globalThis.__octSeq+\"k\").slice(-100);var f=(new Error().stack||\"\").split(\"\\n\").slice(1,5).map(function(x){return x.trim().replace(/^at /,\"\").slice(0,46)}).join(\" <- \");globalThis.__octTrace.push(\"k\"+p+\" \"+f);if(globalThis.__octTrace.length>4)globalThis.__octTrace.shift();}catch(_){}return p;};At=function(v){try{globalThis.__octAtN++;globalThis.__octSeq=(globalThis.__octSeq+\"a\").slice(-100);if(v===false){var f=(new Error().stack||\"\").split(\"\\n\").slice(1,3).map(function(x){return x.trim().replace(/^at /,\"\").slice(0,52)}).join(\" <- \");globalThis.__octTrace.push(\"a0 \"+f);if(globalThis.__octTrace.length>10)globalThis.__octTrace.shift();}}catch(_){}return __at0(v);};globalThis.__octDbg=function(){return {k:k,w:!!w,wf:w?w.flags:0,Ge:Ge,h:h,kt:globalThis.__octKtN,at:globalThis.__octAtN};};globalThis.__octUi=function(){return ui();};}catch(_){}\n");
    }
    out.push_str("\n})();");
    out
}

fn is_js_reserved_keyword(word: &str) -> bool {
    matches!(
        word,
        "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "let"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_regex_preceding_keyword(word: &str) -> bool {
    matches!(
        word,
        "return"
            | "case"
            | "throw"
            | "yield"
            | "await"
            | "typeof"
            | "void"
            | "delete"
            | "in"
            | "instanceof"
            | "new"
            | "of"
            | "else"
            | "do"
    )
}

/// Skip a JS string literal (`'...'` or `"..."`), returning end index.
fn skip_quoted_string(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c == b'\\' && i < bytes.len() {
            i += 1;
            continue;
        }
        if c == quote {
            break;
        }
    }
    i
}

/// Skip a JS regex literal starting at `/` (outside comments/strings).
fn skip_regex_literal(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    let mut in_class = false;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c == b'\\' && i < bytes.len() {
            i += 1;
            continue;
        }
        if c == b'\n' || c == b'\r' {
            break;
        }
        if c == b'[' {
            in_class = true;
        } else if c == b']' {
            in_class = false;
        } else if c == b'/' && !in_class {
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            break;
        }
    }
    i
}

/// Scan a template literal chunk starting right after `` ` `` or a
/// closing `}` of `${...}`. Returns `(end_index, entered_interpolation)`.
fn scan_template_chunk(bytes: &[u8], start: usize) -> (usize, bool) {
    let mut i = start;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'\\' && i + 1 < bytes.len() {
            i += 2;
            continue;
        }
        if c == b'`' {
            return (i + 1, false);
        }
        if c == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
            return (i + 2, true);
        }
        i += 1;
    }
    (i, false)
}

fn scan_module(
    script: &str,
    module_id: Option<&str>,
    resolve: Option<&dyn Fn(&str) -> String>,
    specs: &mut Vec<String>,
    deferred_exports: &mut Vec<(String, String)>,
) -> String {
    let emit = resolve.is_some();
    let bytes = script.as_bytes();
    let mut out = if emit {
        String::with_capacity(script.len() + 256)
    } else {
        String::new()
    };
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut tpl_brace_stack: Vec<usize> = Vec::new();
    let mut at_stmt_start = true;
    let mut can_start_regex = true;
    let mut prev_dot = false;
    let mut prev_ident = false;
    let mut tmp_counter = 0usize;
    let meta_json = module_id
        .map(|id| serde_json::to_string(id).unwrap_or_else(|_| "\"\"".to_string()))
        .unwrap_or_else(|| "\"\"".to_string());

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            if emit {
                out.push('\n');
            }
            i += 1;
            at_stmt_start = true;
            prev_ident = false;
            prev_dot = false;
            continue;
        }
        if b.is_ascii_whitespace() {
            if emit {
                out.push(b as char);
            }
            i += 1;
            continue;
        }
        // Line and block comments.
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                let start = i;
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                if emit {
                    out.push_str(&script[start..i]);
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                if emit {
                    out.push_str(&script[start..i]);
                }
                continue;
            }
        }
        // Regex literal (prevents quotes/braces inside regexes from desyncing).
        if b == b'/' && can_start_regex {
            let end = skip_regex_literal(bytes, i);
            if emit {
                out.push_str(&script[i..end]);
            }
            i = end;
            at_stmt_start = false;
            can_start_regex = false;
            prev_ident = false;
            prev_dot = false;
            continue;
        }
        // Quoted strings.
        if b == b'"' || b == b'\'' {
            let end = skip_quoted_string(bytes, i);
            if emit {
                out.push_str(&script[i..end]);
            }
            i = end;
            at_stmt_start = false;
            can_start_regex = false;
            prev_ident = false;
            prev_dot = false;
            continue;
        }
        // Template literals (with nested `${...}` tracking).
        if b == b'`' {
            let (end, interp) = scan_template_chunk(bytes, i + 1);
            if emit {
                out.push_str(&script[i..end]);
            }
            if interp {
                tpl_brace_stack.push(brace_depth);
                brace_depth += 1;
                at_stmt_start = false;
                can_start_regex = true;
            } else {
                at_stmt_start = false;
                can_start_regex = false;
            }
            i = end;
            prev_ident = false;
            prev_dot = false;
            continue;
        }
        // Identifier / keyword handling.
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &script[start..i];
            if !prev_dot && word == "import" {
                let rest = &script[i..];
                let rb = rest.as_bytes();
                // `import.meta` (may follow unary keywords like `typeof import.meta.url`).
                if rb.starts_with(b".meta") && !rb.get(5).copied().is_some_and(is_ident_cont) {
                    if emit {
                        out.push_str("({url:");
                        out.push_str(&meta_json);
                        out.push_str(",env:{}})");
                    }
                    i += 5;
                    at_stmt_start = false;
                    can_start_regex = false;
                    prev_ident = false;
                    prev_dot = false;
                    continue;
                }
                // Dynamic `import(specifier)` -> resolve against this module's URL.
                let next_after_import = skip_ws_and_comments(bytes, i);
                if bytes.get(next_after_import) == Some(&b'(') {
                    if emit {
                        out.push_str("globalThis.__featherDynamicImportAt(");
                        out.push_str(&meta_json);
                        out.push(')');
                    }
                    at_stmt_start = false;
                    can_start_regex = false;
                    prev_ident = false;
                    prev_dot = false;
                    continue;
                }
                if !prev_ident {
                    // Static import declaration.
                    let next_non_ws = skip_ws_and_comments(bytes, i);
                    let next_b = bytes.get(next_non_ws).copied().unwrap_or(0);
                    let is_unambiguous = matches!(next_b, b'{' | b'*' | b'\'' | b'"');
                    let is_stmt_import = is_unambiguous
                        || (at_stmt_start && brace_depth == 0 && is_ident_start(next_b));
                    if is_stmt_import && next_b != b'(' && next_b != b'.' {
                        let stmt_end = find_stmt_end(bytes, start);
                        let stmt = &script[start..stmt_end];
                        if let Some((replacement, spec)) =
                            rewrite_import_stmt(stmt, resolve, &mut tmp_counter)
                        {
                            if let Some(s) = spec {
                                specs.push(s);
                            }
                            if emit {
                                out.push_str(&replacement);
                            }
                            i = stmt_end;
                            at_stmt_start = true;
                            can_start_regex = true;
                            prev_ident = false;
                            prev_dot = false;
                            continue;
                        }
                    }
                }
            }
            if !prev_dot && !prev_ident && word == "export" {
                let next_non_ws = skip_ws_and_comments(bytes, i);
                let next_b = bytes.get(next_non_ws).copied().unwrap_or(0);
                let is_unambiguous = matches!(next_b, b'{' | b'*');
                let is_stmt_export =
                    is_unambiguous || (at_stmt_start && brace_depth == 0 && is_ident_start(next_b));
                if is_stmt_export {
                    if let Some((consumed, replacement, spec, exports)) =
                        rewrite_export_stmt(&script[start..], resolve)
                    {
                        if let Some(s) = spec {
                            specs.push(s);
                        }
                        deferred_exports.extend(exports);
                        if emit {
                            out.push_str(&replacement);
                        }
                        i = start + consumed;
                        at_stmt_start = replacement.is_empty()
                            || replacement.ends_with(';')
                            || replacement.ends_with('}')
                            || replacement.ends_with('\n');
                        can_start_regex = true;
                        prev_ident = false;
                        prev_dot = false;
                        continue;
                    }
                }
            }
            if emit {
                out.push_str(word);
            }
            at_stmt_start = false;
            can_start_regex = is_regex_preceding_keyword(word);
            prev_ident = true;
            prev_dot = false;
            continue;
        }
        // Numbers.
        if b.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            if emit {
                out.push_str(&script[start..i]);
            }
            at_stmt_start = false;
            can_start_regex = false;
            prev_ident = false;
            prev_dot = false;
            continue;
        }
        // Braces / template literal resume / punctuation.
        match b {
            b'{' => {
                brace_depth += 1;
                if emit {
                    out.push('{');
                }
                i += 1;
                at_stmt_start = true;
                can_start_regex = true;
                prev_ident = false;
                prev_dot = false;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                if tpl_brace_stack.last() == Some(&brace_depth) {
                    tpl_brace_stack.pop();
                    if emit {
                        out.push('}');
                    }
                    let (end, interp) = scan_template_chunk(bytes, i + 1);
                    if emit {
                        out.push_str(&script[i + 1..end]);
                    }
                    if interp {
                        tpl_brace_stack.push(brace_depth);
                        brace_depth += 1;
                        can_start_regex = true;
                    } else {
                        can_start_regex = false;
                    }
                    i = end;
                    at_stmt_start = false;
                } else {
                    if emit {
                        out.push('}');
                    }
                    i += 1;
                    at_stmt_start = brace_depth == 0;
                    can_start_regex = true;
                }
                prev_ident = false;
                prev_dot = false;
            }
            b';' => {
                if emit {
                    out.push(';');
                }
                i += 1;
                at_stmt_start = brace_depth == 0;
                can_start_regex = true;
                prev_ident = false;
                prev_dot = false;
            }
            b'.' => {
                if emit {
                    out.push('.');
                }
                i += 1;
                at_stmt_start = false;
                can_start_regex = false;
                prev_ident = false;
                prev_dot = true;
            }
            b')' | b']' => {
                if emit {
                    out.push(b as char);
                }
                i += 1;
                at_stmt_start = false;
                can_start_regex = false;
                prev_ident = false;
                prev_dot = false;
            }
            b'(' | b'[' | b',' | b':' | b'?' | b'!' | b'=' | b'&' | b'|' | b'^' | b'~' | b'+'
            | b'-' | b'*' | b'%' | b'<' | b'>' | b'/' => {
                if emit {
                    out.push(b as char);
                }
                i += 1;
                at_stmt_start = false;
                can_start_regex = true;
                prev_ident = false;
                prev_dot = false;
            }
            _ => {
                let ch_len = script[i..]
                    .chars()
                    .next()
                    .map(|c| c.len_utf8())
                    .unwrap_or(1);
                if emit {
                    out.push_str(&script[i..i + ch_len]);
                }
                i += ch_len;
                at_stmt_start = false;
                prev_ident = false;
                prev_dot = false;
            }
        }
    }
    out
}

fn skip_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        break;
    }
    i
}

fn find_stmt_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let mut depth = 0i32;
    let mut saw_from = false;
    let mut saw_spec_after_from = false;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let spec_start = i;
            let end = skip_quoted_string(bytes, i);
            i = end;
            if depth == 0 && (saw_from || spec_start == skip_ws_and_comments(bytes, start + 6)) {
                saw_spec_after_from = true;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        if is_ident_start(b) {
            let ws = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            if depth == 0 && &bytes[ws..i] == b"from" {
                saw_from = true;
            }
            continue;
        }
        match b {
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b')' | b']' => {
                depth = (depth - 1).max(0);
                i += 1;
            }
            b';' if depth == 0 => {
                return i + 1;
            }
            b'\n' if depth == 0 && saw_spec_after_from => {
                return i;
            }
            b'\n' if depth == 0 => {
                // Check for side-effect `import "x"\n` without semicolon.
                let after_kw = skip_ws_and_comments(bytes, start + 6);
                if matches!(bytes.get(after_kw), Some(b'"' | b'\'')) {
                    return i;
                }
                // Check if this is `export { ... }\n` without `from`.
                let trim_end = i;
                if bytes[start..trim_end].contains(&b'}') {
                    return i;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    i
}

fn unquote_js_string(raw: &str) -> String {
    let t = raw.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].replace("\\\"", "\"").replace("\\'", "'")
    } else {
        t.to_string()
    }
}

fn parse_named_list(inner: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in inner.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        // Strip inline comments inside `{ a /*x*/ as b }`.
        let mut tokens: Vec<&str> = Vec::new();
        let bytes = p.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            i = skip_ws_and_comments(bytes, i);
            if i >= bytes.len() {
                break;
            }
            if bytes[i] == b'"' || bytes[i] == b'\'' {
                let end = skip_quoted_string(bytes, i);
                tokens.push(&p[i..end]);
                i = end;
            } else if is_ident_start(bytes[i]) {
                let s = i;
                i += 1;
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                tokens.push(&p[s..i]);
            } else {
                i += 1;
            }
        }
        if tokens.len() >= 3 && tokens[1] == "as" {
            out.push((tokens[0].to_string(), tokens[2].to_string()));
        } else if !tokens.is_empty() {
            out.push((tokens[0].to_string(), tokens[0].to_string()));
        }
    }
    out
}

fn split_clause_and_spec(body: &str) -> Option<(&str, String)> {
    let bytes = body.as_bytes();
    let mut i = 0usize;
    let mut depth = 0i32;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = skip_quoted_string(bytes, i);
            continue;
        }
        match b {
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b')' | b']' => {
                depth = (depth - 1).max(0);
                i += 1;
            }
            _ if depth == 0 && is_ident_start(b) => {
                let s = i;
                i += 1;
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                if &bytes[s..i] == b"from" {
                    let clause = body[..s].trim();
                    let spec_start = skip_ws_and_comments(bytes, i);
                    if matches!(bytes.get(spec_start), Some(b'"' | b'\'')) {
                        let spec_end = skip_quoted_string(bytes, spec_start);
                        return Some((clause, unquote_js_string(&body[spec_start..spec_end])));
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn rewrite_import_stmt(
    stmt: &str,
    resolve: Option<&dyn Fn(&str) -> String>,
    tmp_counter: &mut usize,
) -> Option<(String, Option<String>)> {
    let after = stmt.strip_prefix("import")?.trim_end_matches(';').trim();
    if after.is_empty() {
        return None;
    }
    // Side-effect import: `import "spec";`
    if after.starts_with('"') || after.starts_with('\'') {
        let bytes = after.as_bytes();
        let end = skip_quoted_string(bytes, 0);
        let spec = unquote_js_string(&after[..end]);
        return Some((";".to_string(), Some(spec)));
    }
    let (clause, spec) = split_clause_and_spec(after)?;
    let Some(res_fn) = resolve else {
        return Some((String::new(), Some(spec)));
    };
    let resolved = res_fn(&spec);
    let mod_expr = format!(
        "__featherMod({})",
        serde_json::to_string(&resolved).unwrap_or_else(|_| "\"\"".to_string())
    );
    let mut code = String::new();
    let clause = clause.trim();
    if let Some(rest) = clause.strip_prefix('*') {
        let as_name = rest.trim().strip_prefix("as")?.trim();
        code.push_str(&format!("const {as_name}={mod_expr};"));
    } else if let Some(brace_open) = clause.find('{') {
        let brace_close = clause.rfind('}')?;
        let default_part = clause[..brace_open].trim().trim_end_matches(',').trim();
        let named_raw = &clause[brace_open + 1..brace_close];
        let pairs = parse_named_list(named_raw);
        let tmp = *tmp_counter;
        *tmp_counter += 1;
        let mod_var = if !default_part.is_empty() {
            code.push_str(&format!("const __fm{tmp}={mod_expr};"));
            code.push_str(&format!("const {default_part}=__fm{tmp}.default;"));
            format!("__fm{tmp}")
        } else {
            mod_expr
        };
        if !pairs.is_empty() {
            code.push_str("const {");
            for (idx, (imported, local)) in pairs.iter().enumerate() {
                if idx > 0 {
                    code.push(',');
                }
                if imported == local {
                    code.push_str(imported);
                } else {
                    code.push_str(&format!("{imported}: {local}"));
                }
            }
            code.push_str(&format!("}}={mod_var};"));
        }
    } else if let Some(comma) = clause.find(',') {
        let default_name = clause[..comma].trim();
        let star_part = clause[comma + 1..].trim();
        let ns_name = star_part
            .strip_prefix('*')?
            .trim()
            .strip_prefix("as")?
            .trim();
        code.push_str(&format!("const {ns_name}={mod_expr};"));
        code.push_str(&format!("const {default_name}={ns_name}.default;"));
    } else {
        code.push_str(&format!("const {clause}={mod_expr}.default;"));
    }
    Some((code, Some(spec)))
}

#[allow(clippy::type_complexity)]
fn rewrite_export_stmt(
    rest: &str,
    resolve: Option<&dyn Fn(&str) -> String>,
) -> Option<(usize, String, Option<String>, Vec<(String, String)>)> {
    let bytes = rest.as_bytes();
    let after_kw = skip_ws_and_comments(bytes, 6);
    let tail = &rest[after_kw..];
    let tb = tail.as_bytes();
    // 1. `export * ... from "spec"`
    if tb.starts_with(b"*") {
        let end = find_stmt_end(bytes, 0);
        let stmt = rest[..end].trim_end_matches(';').trim();
        let body = stmt.strip_prefix("export")?.trim();
        let (clause, spec) = split_clause_and_spec(body)?;
        let Some(res_fn) = resolve else {
            return Some((end, String::new(), Some(spec), Vec::new()));
        };
        let resolved = res_fn(&spec);
        let mod_expr = format!(
            "__featherMod({})",
            serde_json::to_string(&resolved).unwrap_or_else(|_| "\"\"".to_string())
        );
        let after_star = clause.strip_prefix('*')?.trim();
        let code = if let Some(ns) = after_star.strip_prefix("as").map(str::trim) {
            let ns_json = serde_json::to_string(ns).unwrap_or_else(|_| "\"\"".to_string());
            format!("__exports[{ns_json}]={mod_expr};")
        } else {
            format!("__featherStar({mod_expr});")
        };
        return Some((end, code, Some(spec), Vec::new()));
    }
    // 2. `export { ... } [from "spec"]`
    if tb.starts_with(b"{") {
        let end = find_stmt_end(bytes, 0);
        let stmt = rest[..end].trim_end_matches(';').trim();
        let body = stmt.strip_prefix("export")?.trim();
        if let Some((clause, spec)) = split_clause_and_spec(body) {
            let open = clause.find('{')?;
            let close = clause.rfind('}')?;
            let pairs = parse_named_list(&clause[open + 1..close]);
            let Some(res_fn) = resolve else {
                return Some((end, String::new(), Some(spec), Vec::new()));
            };
            let resolved = res_fn(&spec);
            let mut code = format!(
                "{{const __re=__featherMod({});",
                serde_json::to_string(&resolved).unwrap_or_else(|_| "\"\"".to_string())
            );
            for (imported, exported) in pairs {
                let imp_k = if imported.starts_with('"') || imported.starts_with('\'') {
                    imported
                } else {
                    serde_json::to_string(&imported).unwrap_or_else(|_| "\"\"".to_string())
                };
                let exp_k = if exported.starts_with('"') || exported.starts_with('\'') {
                    exported
                } else {
                    serde_json::to_string(&exported).unwrap_or_else(|_| "\"\"".to_string())
                };
                code.push_str(&format!("__exports[{exp_k}]=__re[{imp_k}];"));
            }
            code.push('}');
            return Some((end, code, Some(spec), Vec::new()));
        }
        let open = body.find('{')?;
        let close = body.rfind('}')?;
        let pairs = parse_named_list(&body[open + 1..close]);
        let mut exports = Vec::with_capacity(pairs.len());
        for (local, exported) in pairs {
            let exp_name = if exported.starts_with('"') || exported.starts_with('\'') {
                unquote_js_string(&exported)
            } else {
                exported
            };
            exports.push((exp_name, local));
        }
        return Some((end, ";".to_string(), None, exports));
    }
    // 3. `export default ...`
    if let Some(after_def) = strip_keyword(tail, "default") {
        let def_ws = skip_ws_and_comments(after_def.as_bytes(), 0);
        let def_tail = &after_def[def_ws..];
        let consumed = rest.len() - def_tail.len();
        // Named function/class default export: hoist binding & alias as `default`.
        for kw in ["async", "function", "class"] {
            if let Some(name) = extract_decl_name(def_tail, kw) {
                return Some((
                    consumed,
                    String::new(),
                    None,
                    vec![("default".to_string(), name)],
                ));
            }
        }
        return Some((consumed, "__exports.default=".to_string(), None, Vec::new()));
    }
    // 4. `export async function name` / `export function name` / `export class name`
    for kw in ["async", "function", "class"] {
        if let Some(name) = extract_decl_name(tail, kw) {
            return Some((after_kw, String::new(), None, vec![(name.clone(), name)]));
        }
    }
    // 5. `export const/let/var ...`
    for kw in ["const", "let", "var"] {
        if let Some(after_decl) = strip_keyword(tail, kw) {
            let names = extract_var_binding_names(after_decl);
            let exports = names
                .into_iter()
                .map(|n| (n.clone(), n))
                .collect::<Vec<_>>();
            return Some((after_kw, String::new(), None, exports));
        }
    }
    None
}

fn strip_keyword<'a>(s: &'a str, kw: &str) -> Option<&'a str> {
    let rest = s.strip_prefix(kw)?;
    if rest.is_empty() || !is_ident_cont(rest.as_bytes()[0]) {
        Some(rest)
    } else {
        None
    }
}

fn extract_decl_name(s: &str, kw: &str) -> Option<String> {
    let mut rest = strip_keyword(s, kw)?;
    if kw == "async" {
        let i = skip_ws_and_comments(rest.as_bytes(), 0);
        rest = strip_keyword(&rest[i..], "function")?;
    }
    let bytes = rest.as_bytes();
    let mut i = skip_ws_and_comments(bytes, 0);
    if (kw == "function" || kw == "async") && bytes.get(i) == Some(&b'*') {
        i = skip_ws_and_comments(bytes, i + 1);
    }
    let start = i;
    if i >= bytes.len() || !is_ident_start(bytes[i]) {
        return None;
    }
    i += 1;
    while i < bytes.len() && is_ident_cont(bytes[i]) {
        i += 1;
    }
    Some(rest[start..i].to_string())
}

/// Extract top-level binding names declared in `const/let/var <rest>;`
/// (handles simple idents, `{ a, b: c }`, `[a, b]`, comma declarators,
/// skipping initializers after `=`).
fn extract_var_binding_names(s: &str) -> Vec<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    let mut expecting_name = true;
    let mut depth = 0i32;
    let mut in_init = false;
    let mut tpl_stack: Vec<i32> = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            i = skip_quoted_string(bytes, i);
            continue;
        }
        if b == b'`' {
            let (end, interp) = scan_template_chunk(bytes, i + 1);
            if interp {
                tpl_stack.push(depth);
                depth += 1;
            }
            i = end;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        if b.is_ascii_whitespace() {
            if b == b'\n' && depth == 0 && !expecting_name {
                break;
            }
            i += 1;
            continue;
        }
        if in_init {
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] != b'/' && bytes[i + 1] != b'*' {
                let mut k = i;
                while k > 0 && bytes[k - 1].is_ascii_whitespace() {
                    k -= 1;
                }
                let prev = if k > 0 { bytes[k - 1] } else { b'=' };
                if matches!(
                    prev,
                    b'=' | b'(' | b'[' | b'{' | b',' | b':' | b'?' | b'!' | b';'
                ) {
                    i = skip_regex_literal(bytes, i);
                    continue;
                }
            }
            match b {
                b'{' | b'(' | b'[' => {
                    depth += 1;
                    i += 1;
                }
                b'}' | b')' | b']' => {
                    depth -= 1;
                    if b == b'}' && tpl_stack.last() == Some(&depth) {
                        tpl_stack.pop();
                        let (end, interp) = scan_template_chunk(bytes, i + 1);
                        if interp {
                            tpl_stack.push(depth);
                            depth += 1;
                        }
                        i = end;
                        continue;
                    }
                    i += 1;
                    if depth < 0 {
                        break;
                    }
                }
                b',' if depth == 0 => {
                    in_init = false;
                    expecting_name = true;
                    i += 1;
                }
                b';' if depth == 0 => break,
                _ => i += 1,
            }
            continue;
        }
        match b {
            b';' if depth == 0 => break,
            b'=' if depth == 0 => {
                in_init = true;
                expecting_name = false;
                i += 1;
            }
            b',' if depth == 0 => {
                expecting_name = true;
                i += 1;
            }
            b'{' | b'[' => {
                depth += 1;
                expecting_name = true;
                i += 1;
            }
            b'}' | b']' => {
                depth = (depth - 1).max(0);
                expecting_name = false;
                i += 1;
            }
            b':' => {
                // In `{ key: alias }`, discard `key` and keep `alias`.
                if depth > 0 {
                    out.pop();
                    expecting_name = true;
                }
                i += 1;
            }
            b'=' if depth > 0 => {
                // Skip default value inside destructuring until `,` or closing bracket.
                i += 1;
                let base = depth;
                while i < bytes.len() {
                    let c = bytes[i];
                    if c == b'"' || c == b'\'' {
                        i = skip_quoted_string(bytes, i);
                        continue;
                    }
                    if matches!(c, b'{' | b'(' | b'[') {
                        depth += 1;
                    } else if matches!(c, b'}' | b')' | b']') {
                        if depth == base {
                            break;
                        }
                        depth -= 1;
                    } else if c == b',' && depth == base {
                        i += 1;
                        expecting_name = true;
                        break;
                    }
                    i += 1;
                }
            }
            _ if is_ident_start(b) && expecting_name => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                let ident = &s[start..i];
                if ident != "true" && ident != "false" && ident != "null" {
                    out.push(ident.to_string());
                }
                expecting_name = false;
            }
            _ => i += 1,
        }
    }
    out
}

/// Workaround for boa-dev/boa#5351 in boa_engine 0.21.1:
/// `PutLexicalValue` panics with `index out of bounds: the len is 0
/// but the index is 0` when a class `constructor(...) { ... }` body
/// declares top-level `const`/`let` bindings (hit directly by GitHub
/// `core.js`). Rewriting those declarations to `var` avoids
/// `PutLexicalValue` while preserving runtime behavior.
pub(crate) fn workaround_boa_ctor_lexical(script: &str) -> std::borrow::Cow<'_, str> {
    if !script.contains("constructor") {
        return std::borrow::Cow::Borrowed(script);
    }
    let bytes = script.as_bytes();
    let mut out = String::with_capacity(script.len());
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut tpl_stack: Vec<usize> = Vec::new();
    let mut ctor_depths: Vec<usize> = Vec::new();
    let mut pending_ctor_open = false;
    let mut can_start_regex = true;
    let mut prev_dot = false;
    let mut changed = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                let start = i;
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&script[start..i]);
                continue;
            }
            if bytes[i + 1] == b'*' {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&script[start..i]);
                continue;
            }
        }
        if b == b'/' && can_start_regex {
            let end = skip_regex_literal(bytes, i);
            out.push_str(&script[i..end]);
            i = end;
            can_start_regex = false;
            prev_dot = false;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let end = skip_quoted_string(bytes, i);
            out.push_str(&script[i..end]);
            i = end;
            can_start_regex = false;
            prev_dot = false;
            continue;
        }
        if b == b'`' {
            let (end, interp) = scan_template_chunk(bytes, i + 1);
            out.push_str(&script[i..end]);
            if interp {
                tpl_stack.push(brace_depth);
                brace_depth += 1;
                can_start_regex = true;
            } else {
                can_start_regex = false;
            }
            i = end;
            prev_dot = false;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &script[start..i];
            if !prev_dot && word == "constructor" {
                let p = skip_ws_and_comments(bytes, i);
                if bytes.get(p) == Some(&b'(') {
                    let mut j = p + 1;
                    let mut pdepth = 1usize;
                    while j < bytes.len() && pdepth > 0 {
                        let c = bytes[j];
                        if c == b'"' || c == b'\'' {
                            j = skip_quoted_string(bytes, j);
                            continue;
                        }
                        if c == b'(' {
                            pdepth += 1;
                        } else if c == b')' {
                            pdepth = pdepth.saturating_sub(1);
                        }
                        j += 1;
                    }
                    let after_p = skip_ws_and_comments(bytes, j);
                    if bytes.get(after_p) == Some(&b'{') {
                        pending_ctor_open = true;
                    }
                }
            }
            let in_ctor_body = ctor_depths.last() == Some(&brace_depth);
            if !prev_dot && in_ctor_body && (word == "const" || word == "let") {
                let next_p = skip_ws_and_comments(bytes, i);
                let nb = bytes.get(next_p).copied().unwrap_or(0);
                if nb != b':'
                    && nb != b'='
                    && nb != b'('
                    && nb != b'.'
                    && nb != b','
                    && nb != b')'
                    && nb != b'}'
                    && nb != b';'
                {
                    out.push_str("var");
                    changed = true;
                    can_start_regex = false;
                    prev_dot = false;
                    continue;
                }
            }
            out.push_str(word);
            can_start_regex = is_regex_preceding_keyword(word);
            prev_dot = false;
            continue;
        }
        match b {
            b'{' => {
                brace_depth += 1;
                if pending_ctor_open {
                    ctor_depths.push(brace_depth);
                    pending_ctor_open = false;
                }
                out.push('{');
                i += 1;
                can_start_regex = true;
                prev_dot = false;
            }
            b'}' => {
                if ctor_depths.last() == Some(&brace_depth) {
                    ctor_depths.pop();
                }
                brace_depth = brace_depth.saturating_sub(1);
                if tpl_stack.last() == Some(&brace_depth) {
                    tpl_stack.pop();
                    out.push('}');
                    let (end, interp) = scan_template_chunk(bytes, i + 1);
                    out.push_str(&script[i + 1..end]);
                    if interp {
                        tpl_stack.push(brace_depth);
                        brace_depth += 1;
                        can_start_regex = true;
                    } else {
                        can_start_regex = false;
                    }
                    i = end;
                } else {
                    out.push('}');
                    i += 1;
                    can_start_regex = true;
                }
                prev_dot = false;
            }
            b'.' => {
                out.push('.');
                i += 1;
                can_start_regex = false;
                prev_dot = true;
            }
            b')' | b']' => {
                out.push(b as char);
                i += 1;
                can_start_regex = false;
                prev_dot = false;
            }
            b'(' | b'[' | b',' | b':' | b';' | b'?' | b'!' | b'=' | b'&' | b'|' | b'^' | b'~'
            | b'+' | b'-' | b'*' | b'%' | b'<' | b'>' | b'/' => {
                out.push(b as char);
                i += 1;
                can_start_regex = true;
                prev_dot = false;
            }
            _ => {
                let ch_len = script[i..]
                    .chars()
                    .next()
                    .map(|c| c.len_utf8())
                    .unwrap_or(1);
                out.push_str(&script[i..i + ch_len]);
                i += ch_len;
                can_start_regex = false;
                prev_dot = false;
            }
        }
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(script)
    }
}

/// Rewrite dynamic `import(...)` expressions in classic scripts to
/// `globalThis.__featherDynamicImport(...)` so import-map-backed
/// lazy module loading works outside native Boa `ModuleLoader`.
pub fn rewrite_dynamic_import(script: &str) -> std::borrow::Cow<'_, str> {
    if !script.contains("import") {
        return std::borrow::Cow::Borrowed(script);
    }
    let bytes = script.as_bytes();
    let mut out = String::with_capacity(script.len() + 64);
    let mut i = 0usize;
    let mut changed = false;
    let mut prev_dot = false;
    let mut can_start_regex = true;
    let mut brace_depth = 0usize;
    let mut tpl_stack: Vec<usize> = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            out.push(b as char);
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                let start = i;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&script[start..i]);
                continue;
            }
            if bytes[i + 1] == b'*' {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&script[start..i]);
                continue;
            }
        }
        if b == b'/' && can_start_regex {
            let end = skip_regex_literal(bytes, i);
            out.push_str(&script[i..end]);
            i = end;
            can_start_regex = false;
            prev_dot = false;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let end = skip_quoted_string(bytes, i);
            out.push_str(&script[i..end]);
            i = end;
            can_start_regex = false;
            prev_dot = false;
            continue;
        }
        if b == b'`' {
            let (end, interp) = scan_template_chunk(bytes, i + 1);
            out.push_str(&script[i..end]);
            if interp {
                tpl_stack.push(brace_depth);
                brace_depth += 1;
                can_start_regex = true;
            } else {
                can_start_regex = false;
            }
            i = end;
            prev_dot = false;
            continue;
        }
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let word = &script[start..i];
            if !prev_dot && word == "import" {
                let next_p = skip_ws_and_comments(bytes, i);
                if bytes.get(next_p) == Some(&b'(') {
                    out.push_str("globalThis.__featherDynamicImport");
                    changed = true;
                    can_start_regex = false;
                    prev_dot = false;
                    continue;
                }
            }
            out.push_str(word);
            can_start_regex = matches!(
                word,
                "return"
                    | "throw"
                    | "case"
                    | "in"
                    | "of"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "await"
                    | "yield"
            );
            prev_dot = false;
            continue;
        }
        if b == b'{' {
            brace_depth += 1;
            out.push('{');
            i += 1;
            can_start_regex = true;
            prev_dot = false;
            continue;
        }
        if b == b'}' {
            brace_depth = brace_depth.saturating_sub(1);
            if tpl_stack.last().copied() == Some(brace_depth) {
                tpl_stack.pop();
                let (end, interp) = scan_template_chunk(bytes, i + 1);
                out.push('}');
                out.push_str(&script[i + 1..end]);
                if interp {
                    tpl_stack.push(brace_depth);
                    brace_depth += 1;
                    can_start_regex = true;
                } else {
                    can_start_regex = false;
                }
                i = end;
                prev_dot = false;
                continue;
            }
            out.push('}');
            i += 1;
            can_start_regex = true;
            prev_dot = false;
            continue;
        }
        let ch = script[i..].chars().next().unwrap_or(b as char);
        out.push(ch);
        i += ch.len_utf8();
        prev_dot = ch == '.';
        can_start_regex = matches!(
            ch,
            '(' | '['
                | ','
                | ';'
                | ':'
                | '?'
                | '='
                | '!'
                | '&'
                | '|'
                | '^'
                | '~'
                | '+'
                | '-'
                | '*'
                | '%'
                | '<'
                | '>'
        );
    }
    if changed {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(script)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_and_transpiles_github_rspack_shape() {
        let src = r#"import*as e from"react";export const __rspack_esm_ids=[29111];export const __webpack_modules__={1(){const re=/["'}]/g;return re}};import{__webpack_require__ as t}from"@github/wp-runtime";t.C(e);"#;
        let specs = collect_module_specifiers(src);
        assert_eq!(specs, vec!["react", "@github/wp-runtime"]);
        let js = transpile_module_to_script(src, "https://github.com/core.js", |s| {
            format!("https://github.com/mod/{s}")
        });
        assert!(js.contains("const e=__featherMod(\"https://github.com/mod/react\");"));
        assert!(js.contains(
            "const {__webpack_require__: t}=__featherMod(\"https://github.com/mod/@github/wp-runtime\");"
        ));
        assert!(js.contains("Object.defineProperty(__exports,\"__rspack_esm_ids\""));
        assert!(js.contains("Object.defineProperty(__exports,\"__webpack_modules__\""));
        assert!(!js.contains("import{"));
    }

    #[test]
    fn collects_and_transpiles_gemini_rolldown_shape() {
        let src =
            r#"import{messages as e}from"@messages/sidenav.js";const cy=42;export{cy as $,};"#;
        let specs = collect_module_specifiers(src);
        assert_eq!(specs, vec!["@messages/sidenav.js"]);
        let js = transpile_module_to_script(src, "https://gemini/idx.js", |s| s.to_string());
        assert!(js.contains("const {messages: e}=__featherMod(\"@messages/sidenav.js\");"));
        assert!(js.contains("Object.defineProperty(__exports,\"$\""));
        assert!(js.contains("return cy;"));
    }

    #[test]
    fn handles_default_star_reexport_and_import_meta() {
        let src = r#"import def,{a,b as c}from"./dep.js";export * from"./all.js";export{x as y}from"./re.js";export default function greet(){return import.meta.url;}"#;
        let specs = collect_module_specifiers(src);
        assert_eq!(specs, vec!["./dep.js", "./all.js", "./re.js"]);
        let js = transpile_module_to_script(src, "https://ex/m.js", |s| format!("R:{s}"));
        assert!(js.contains("const def=__fm0.default;"));
        assert!(js.contains("const {a,b: c}=__fm0;"));
        assert!(js.contains("__featherStar(__featherMod(\"R:./all.js\"));"));
        assert!(js.contains("__exports[\"y\"]=__re[\"x\"];"));
        assert!(js.contains("Object.defineProperty(__exports,\"default\""));
        assert!(js.contains("({url:\"https://ex/m.js\",env:{}}).url"));
    }

    #[test]
    fn template_literal_with_braces_does_not_desync() {
        let src = r#"const s=`a ${x ? "}" : '"'} b`;export const ok=1;"#;
        let js = transpile_module_to_script(src, "https://ex/t.js", |s| s.to_string());
        assert!(js.contains("Object.defineProperty(__exports,\"ok\""));
        assert!(js.contains("const ok=1;"));
    }

    #[test]
    fn typeof_import_meta_url_rewrites_in_wp_runtime() {
        let src = r#"if("string"==typeof import.meta.url)c=import.meta.url;export{c as __webpack_require__};"#;
        let js = transpile_module_to_script(src, "https://gh/wp.js", |s| s.to_string());
        assert!(!js.contains("import.meta"));
        assert!(js.contains(r#"typeof ({url:"https://gh/wp.js",env:{}}).url"#));
    }

    #[test]
    fn template_inside_exported_object_does_not_leak_keyword() {
        let src = r#"export const __webpack_modules__={1(){throw new Error(`id "${t}"`);}};import{x}from"./dep.js";"#;
        let js = transpile_module_to_script(src, "https://gh/lp.js", |s| s.to_string());
        assert!(!js.contains("return new;"));
        assert!(js.contains("Object.defineProperty(__exports,\"__webpack_modules__\""));
    }

    #[test]
    fn rewrites_const_and_let_in_class_constructor() {
        let src = r#"class A{constructor(c){const{getHasher}=c;let x=1;const obj={let:2};this.f=()=>getHasher(x+obj.let);}}"#;
        let out = workaround_boa_ctor_lexical(src);
        assert!(out.contains("var{getHasher}=c;"));
        assert!(out.contains("var x=1;"));
        assert!(out.contains("obj={let:2}"));
    }

    #[test]
    fn rewrites_dynamic_import_in_classic_and_module_scripts() {
        let src = r#"const f = e => import(e); const g = obj.import(1); const s = "import(x)";"#;
        let out = rewrite_dynamic_import(src);
        assert!(out.contains("e => globalThis.__featherDynamicImport(e)"));
        assert!(out.contains("obj.import(1)"));
        assert!(out.contains("\"import(x)\""));
        let m = transpile_module_to_script(
            "export const go = x => import(x);",
            "https://ex/a.js",
            |s| s.to_string(),
        );
        assert!(m.contains(r#"globalThis.__featherDynamicImportAt("https://ex/a.js")(x)"#));
    }

    #[test]
    fn transpile_binds_dynamic_import_to_module_url() {
        let out = transpile_module_to_script(
            "export const load = () => import('./Chunk-ABC.js');",
            "https://cdn.example.test/app/entry.js",
            |s| s.to_owned(),
        );
        assert!(
            out.contains(
                r#"globalThis.__featherDynamicImportAt("https://cdn.example.test/app/entry.js")('./Chunk-ABC.js')"#
            ),
            "unexpected transpile output: {out}"
        );
    }
}
