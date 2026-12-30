{
  "nbformat": 4,
  "nbformat_minor": 5,
  "metadata": {
    "jupytext": {
      "main_language": "rust",
      "notebook_metadata_filter": "-all",
      "cell_metadata_filter": "-all",
      "text_representation": {
        "extension": ".rs",
        "format_name": "light"
      }
    }
  },
  "cells": [
    {
      "id": "b580c677",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "use super::*;\nuse std::hash::BuildHasher;",
      "outputs": []
    },
    {
      "id": "7aebc537",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "/// How one `BASH_FUNC_*%%` entry's import failed, split the way GNU\n/// splits it (rubash#2728). The caller owns printing: both classes end\n/// with the single `error importing function definition` line\n/// (variables.c:441), but what precedes it differs by class.\npub(in crate::executor) enum ImportedFunctionFailure {\n    /// The value engaged the import (starts with `() {`) but the\n    /// parser rejected the rebuilt definition: GNU's parse_and_execute\n    /// prints the parser's own diagnostics (builtins/evalstring.c,\n    /// parse_command failure arm) \u2014 `(line, message)` pairs in GNU's\n    /// line numbering (the definition's first line is line 0) \u2014 and\n    /// NO warning line.\n    Parse {\n        name: String,\n        diagnostics: Vec<(usize, String)>,\n    },\n    /// The value parsed but is not one straight function definition\n    /// (builtins/evalstring.c:465-486 SEVAL_FUNCDEF check): GNU prints\n    /// `warning: <name>: ignoring function definition attempt` and\n    /// nothing else before the caller's error line.\n    IgnoredAttempt { name: String },\n}",
      "outputs": []
    },
    {
      "id": "52b11e48",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn import_exported_functions_from_env<S: BuildHasher>(\n    env_vars: &HashMap<String, String, S>,\n) -> (\n    HashMap<String, FunctionBody>,\n    HashMap<String, crate::executor::FunctionDefInfo>,\n    Vec<ImportedFunctionFailure>,\n) {\n    let mut functions = HashMap::new();\n    let mut def_infos = HashMap::new();\n    let mut failed = Vec::new();\n    for (env_name, value) in env_vars {\n        let Some(name) = imported_function_name(env_name) else {\n            continue;\n        };\n        let (body, def_redirects) = match classify_exported_function_value(name, value) {\n            ExportedFunctionParse::Defined(body, def_redirects) => (body, def_redirects),\n            // GNU variables.c: the `() {` prefix check failed, so the\n            // entry never engaged the function import \u2014 it is bound as\n            // an ordinary variable and the function silently stays\n            // undefined. Not a failure, no diagnostic (rubash#2728).\n            ExportedFunctionParse::NotAFunctionValue => continue,\n            ExportedFunctionParse::ParseFailure(diagnostics) => {\n                failed.push(ImportedFunctionFailure::Parse {\n                    name: name.to_string(),\n                    diagnostics,\n                });\n                continue;\n            }\n            ExportedFunctionParse::IgnoredAttempt => {\n                failed.push(ImportedFunctionFailure::IgnoredAttempt {\n                    name: name.to_string(),\n                });\n                continue;\n            }\n        };\n        functions.insert(\n            name.to_string(),\n            Rc::new(crate::executor::function_body::FunctionAst::new(body)),\n        );\n        // The exportstr carries the function-definition redirections after\n        // the closing brace (`() { ... } 1>&2`), the way GNU's\n        // named_function_string(FUNC_EXTERNAL) renders them, so a re-imported\n        // function still prints them.\n        def_infos.insert(\n            name.to_string(),\n            crate::executor::FunctionDefInfo {\n                body_kind: Some(crate::parser::FunctionBodyKind::BraceGroup),\n                def_redirects,\n            },\n        );\n    }\n    (functions, def_infos, failed)\n}",
      "outputs": []
    },
    {
      "id": "1f5470e6",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn imported_function_name(env_name: &str) -> Option<&str> {\n    let name = env_name.strip_prefix(\"BASH_FUNC_\")?.strip_suffix(\"%%\")?;\n    if is_imported_function_name(name) {\n        Some(name)\n    } else {\n        None\n    }\n}",
      "outputs": []
    },
    {
      "id": "323e2354",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn is_imported_function_name(name: &str) -> bool {\n    !name.is_empty()\n        && !name.contains('=')\n        && !name\n            .chars()\n            .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | '{' | '}' | ';' | '&' | '|'))\n}",
      "outputs": []
    },
    {
      "id": "397a6a29",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn is_exportable_function_name(name: &str) -> bool {\n    is_imported_function_name(name) && !name.contains('/') && !name.contains('\\\\')\n}",
      "outputs": []
    },
    {
      "id": "d1257d8d",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "/// The four outcomes of one exported-function value, mirroring GNU's\n/// import decision tree (rubash#2728):\n/// variables.c:395-446 (initialize_shell_variables, FUNCTION_IMPORT)\n/// gates on STREQN(\"() {\", string, 4) over the RAW value, rebuilds\n/// `name + \" \" + value`, and runs parse_and_execute with\n/// SEVAL_FUNCDEF|SEVAL_ONECMD (builtins/evalstring.c).\npub(in crate::executor) enum ExportedFunctionParse {\n    /// One straight function definition: defined, att_exported kept.\n    Defined(Vec<CommandNode>, Vec<crate::parser::Redirect>),\n    /// The `() {` prefix check failed: the entry is an ordinary\n    /// variable; the function silently stays undefined.\n    NotAFunctionValue,\n    /// parse_command failed: the parser's diagnostics, as\n    /// `(line, message)` pairs in GNU's line numbering.\n    ParseFailure(Vec<(usize, String)>),\n    /// Parsed, but not one straight function definition\n    /// (evalstring.c:465-486): rejected with the warning line.\n    IgnoredAttempt,\n}",
      "outputs": []
    },
    {
      "id": "61f8cec6",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn classify_exported_function_value(\n    name: &str,\n    value: &str,\n) -> ExportedFunctionParse {\n    // variables.c:404: STREQN(\"() {\", string, 4) on the raw value \u2014\n    // no trim: a leading space or a missing space after `()` means\n    // the entry never engages the import at all.\n    if !value.starts_with(\"() {\") {\n        return ExportedFunctionParse::NotAFunctionValue;\n    }\n    // variables.c:415-424: the definition text is rebuilt as\n    // `name + \" \" + value` and parsed under the function's own name.\n    let synthetic = format!(\"{name} {value}\");\n    // The import re-reads a definition the exporting shell already\n    // parsed legally, so it reads with the extglob parse gate open \u2014\n    // the reading function_body's export_reparses / parse_pending pin\n    // for this very text (\"read as the startup import reads it (with\n    // the gate open)\"). A fresh process starts with the gate off, so\n    // without this every extglob-bodied definition died here with a\n    // syntax error at its first extglob pattern \u2014 the\n    // bash-completion `_comp_*` family exported by an MSYS2/Git-bash\n    // parent is the field case (niubash#1508). The ambient gate is\n    // restored untouched: ordinary script text keeps whatever gate\n    // its own shopt cadence dictates.\n    let saved_gate = crate::lexer::parse_extended_glob();\n    crate::lexer::set_parse_extended_glob(true);\n    let tokens = crate::lexer::tokenize(&synthetic);\n    let ast = crate::parser::parse(&tokens);\n    crate::lexer::set_parse_extended_glob(saved_gate);\n    // A syntax error anywhere in the definition bubbles to the top\n    // command's marker assignments (parser propagate_subtree_parse_\n    // error), which is exactly the unit GNU's parse_command aborts.\n    if let Some(marked) = ast\n        .commands\n        .iter()\n        .find(|command| command.has_parse_error_marker())\n    {\n        return ExportedFunctionParse::ParseFailure(import_parse_diagnostics(marked, &synthetic));\n    }\n    let straight_definition = |cmd: &CommandNode| {\n        cmd.function_command\n            .as_ref()\n            .filter(|func| func.name == name)\n            .map(|func| {\n                (\n                    func.body.clone(),\n                    crate::parser::ast_print::collected_redirects(cmd),\n                )\n            })\n    };\n    match ast.commands.as_slice() {\n        [only] => match straight_definition(only) {\n            Some((body, def_redirects)) => ExportedFunctionParse::Defined(body, def_redirects),\n            None => ExportedFunctionParse::IgnoredAttempt,\n        },\n        [first, second, ..] => {\n            // SEVAL_ONECMD (evalstring.c:577): parse_and_execute stops\n            // after the first command, so input on LATER lines is never\n            // read and the definition stands; a second command sharing\n            // the definition's line means the parsed unit was not one\n            // straight definition (the ShellShock shape).\n            let def_end = first.end_line.or(first.line).unwrap_or(1);\n            let next_line = second.line.unwrap_or(usize::MAX);\n            if next_line > def_end {\n                if let Some((body, def_redirects)) = straight_definition(first) {\n                    return ExportedFunctionParse::Defined(body, def_redirects);\n                }\n            }\n            ExportedFunctionParse::IgnoredAttempt\n        }\n        [] => ExportedFunctionParse::IgnoredAttempt,\n    }\n}",
      "outputs": []
    },
    {
      "id": "39d70b46",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "/// The parser's own diagnostics for a rejected import, in the shape\n/// GNU's yyerror path prints them (parse.y report_syntax_error via\n/// error.c parser_error): a `syntax error ...` line, plus \u2014 for the\n/// near-token and plain classes \u2014 the offending line echoed verbatim.\n/// Lines are converted to GNU's string-input numbering: the\n/// definition's first line is line 0 where the synthetic text counts\n/// it as line 1.\nfn import_parse_diagnostics(cmd: &CommandNode, synthetic: &str) -> Vec<(usize, String)> {\n    let gnu_line = |line: usize| line.saturating_sub(1);\n    // The offending-line echo shares the diagnostic's GNU line number\n    // and reproduces that line of the rebuilt definition verbatim.\n    let echo = |line: usize| -> (usize, String) {\n        let text = synthetic\n            .lines()\n            .nth(line.saturating_sub(1))\n            .unwrap_or_default();\n        (gnu_line(line), format!(\"`{text}'\"))\n    };\n    if let Some(spec) = cmd.get_assignment(\"__RUBASH_PARSE_ERROR_NEAR__\") {\n        let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);\n        let token = fields.next().unwrap_or_default();\n        let line = fields\n            .next()\n            .and_then(|value| value.parse::<usize>().ok())\n            .unwrap_or_else(|| cmd.line.unwrap_or(1));\n        return vec![\n            (\n                gnu_line(line),\n                format!(\"syntax error near unexpected token `{token}'\"),\n            ),\n            echo(line),\n        ];\n    }\n    if let Some(spec) = cmd.get_assignment(\"__RUBASH_PARSE_ERROR_EOF_COMPOUND__\") {\n        let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);\n        let compound_name = fields.next().unwrap_or(\"(\");\n        let open_line = fields\n            .next()\n            .and_then(|value| value.parse::<usize>().ok())\n            .unwrap_or(1);\n        let eof_line = fields\n            .next()\n            .and_then(|value| value.parse::<usize>().ok())\n            .unwrap_or(1);\n        return vec![(\n            gnu_line(eof_line),\n            format!(\n                \"syntax error: unexpected end of file from `{compound_name}' command on line {}\",\n                gnu_line(open_line)\n            ),\n        )];\n    }\n    if cmd.has_assignment(\"__RUBASH_PARSE_ERROR_EOF__\") {\n        let line = cmd.line.unwrap_or(1);\n        return vec![(line, \"syntax error: unexpected end of file\".to_string())];\n    }\n    if let Some(spec) = cmd.get_assignment(\"__RUBASH_PARSE_ERROR_COND__\") {\n        // Conditional diagnostics carry their own message fields after\n        // (shape, token, line): (line, message) pairs, each rendered\n        // verbatim \u2014 the same reading command_execute's COND arm uses.\n        let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);\n        let _shape = fields.next();\n        let _token = fields.next();\n        let _line = fields.next();\n        let mut out = Vec::new();\n        while let (Some(line), Some(message)) = (fields.next(), fields.next()) {\n            let line = line.parse::<usize>().unwrap_or(1);\n            out.push((gnu_line(line), message.to_string()));\n        }\n        if !out.is_empty() {\n            return out;\n        }\n    }\n    let message = cmd\n        .get_assignment(\"__RUBASH_PARSE_ERROR__\")\n        .map(String::as_str)\n        .unwrap_or(\"unexpected token\");\n    let line = cmd.line.unwrap_or(1);\n    if message.starts_with(\"syntax error:\") || message.starts_with(\"unexpected EOF\") {\n        vec![(gnu_line(line), message.to_string())]\n    } else {\n        vec![\n            (gnu_line(line), format!(\"syntax error near {message}\")),\n            echo(line),\n        ]\n    }\n}",
      "outputs": []
    },
    {
      "id": "cd421b4f",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn parse_exported_function_body(\n    value: &str,\n) -> Option<(Vec<CommandNode>, Vec<crate::parser::Redirect>)> {\n    // Carrier-comparison callers (compound_exec) only need the\n    // defined-or-not reading under a name that is already a live\n    // function; the name is irrelevant to the body shape, so reuse\n    // the classifier under a placeholder.\n    match classify_exported_function_value(\"__rubash_carrier_probe\", value) {\n        ExportedFunctionParse::Defined(body, def_redirects) => Some((body, def_redirects)),\n        _ => None,\n    }\n}",
      "outputs": []
    },
    {
      "id": "0d73360c",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn exported_function_env_name(name: &str) -> String {\n    format!(\"BASH_FUNC_{name}%%\")\n}",
      "outputs": []
    },
    {
      "id": "7cf1829b",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn exported_function_env_value(\n    body: &[CommandNode],\n    def_redirects: &[crate::parser::Redirect],\n) -> String {\n    if body.is_empty() {\n        if def_redirects.is_empty() {\n            \"() { :; }\".to_string()\n        } else {\n            format!(\"() {{ :; }}{}\", redirect_suffix_text(def_redirects))\n        }\n    } else {\n        // GNU variables.c:4875 make_env_array_from_var_list renders every\n        // exported function with named_function_string(NULL, cmd, 0) \u2014 a\n        // full AST reprint (comments dropped at parse, `$'..'` words\n        // carried decoded and single-quoted) in the non-multiline export\n        // form: indentation 1 / indentation_amount 0 (print_cmd.c:1428-\n        // 1431), so `() {  a;\\n b\\n}` with nested keywords at one space.\n        // The connector rules (`;` separator, `;`-after-newline\n        // suppression, `&`-connector space) live in the printer's\n        // print_command_list, the same port declare -f uses (rubash#1057,\n        // #294, #2500).\n        crate::parser::ast_print::exported_function_string(body, def_redirects)\n    }\n}",
      "outputs": []
    },
    {
      "id": "aaf61e2a",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "/// Function-definition redirections rendered after the closing brace of an\n/// exportstr value (print_cmd.c prints them via print_redirection_list).\nfn redirect_suffix_text(def_redirects: &[crate::parser::Redirect]) -> String {\n    if def_redirects.is_empty() {\n        return String::new();\n    }\n    format!(\n        \" {}\",\n        crate::parser::ast_print::redirect_list_text(def_redirects)\n    )\n}",
      "outputs": []
    },
    {
      "id": "c82260aa",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "/// Whether an export/readonly invocation diverts to its `-f`\n/// function face: a MINUS-signed `f` in the option region, scanned\n/// with the row's own machine (Stage-2 \u2463 Phase 4 \u2014 the old\n/// `contains('f')` walk also fired on an `f` after an invalid\n/// letter, e.g. `-Zf`, which the machine stops at). Diagnostics go\n/// to a discard sink: the face reports them itself.\nfn setattr_args_request_functions(row_name: &str, args: &[String]) -> bool {\n    let Some(row) = crate::executor::builtin_table::builtin_table_row(row_name) else {\n        return false;\n    };\n    let mut sink = Vec::new();\n    let mut diag = crate::executor::builtin_diag::Diag::new(row, &mut sink);\n    let mut opt = crate::executor::builtin_opt::BuiltinOpt::new(row, args, &mut diag, false);\n    loop {\n        match opt.next() {\n            crate::executor::builtin_opt::OptEvent::Opt(c) => {\n                if c == b'f' && opt.opttype() == b'-' {\n                    return true;\n                }\n            }\n            crate::executor::builtin_opt::OptEvent::OptArg(_, _) => {}\n            crate::executor::builtin_opt::OptEvent::Help\n            | crate::executor::builtin_opt::OptEvent::End => return false,\n        }\n    }\n}",
      "outputs": []
    },
    {
      "id": "a7905b8c",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn export_args_request_functions(args: &[String]) -> bool {\n    setattr_args_request_functions(\"export\", args)\n}",
      "outputs": []
    },
    {
      "id": "8e9aab13",
      "cell_type": "code",
      "metadata": {},
      "execution_count": null,
      "source": "pub(in crate::executor) fn readonly_args_request_functions(args: &[String]) -> bool {\n    setattr_args_request_functions(\"readonly\", args)\n}",
      "outputs": []
    }
  ]
}