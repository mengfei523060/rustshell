//! 命令模板参数替换（P4，PLAN §3.8/§2.3）：`{占位符}` 语法 + params_json 参数定义。
//!
//! - **params_json 格式**：`[{"name":"mount","default":"/","required":true}, ...]`
//!   （name 必填；default/required 可省略，缺省 = 无默认/非必填）。
//! - **替换规则**：body 中每个 `{name}` 替换为对应参数值——用户填写值优先，
//!   其次 default；必填且无值 → `Err`（列出缺失名）；选填且无默认 → 替换为空串。
//! - **转义保护**：`$` 紧邻的 `{name}` **不替换**（保护 shell 变量 `${HOME}`/`${path}`
//!   不被同名参数误伤）；未定义的 `{foo}` 原样保留。
//! - **值按字面替换**：不做 shell 转义（用户自行在模板/参数值中加引号），
//!   含空格/引号/`$`/反引号的值原样写入。
//! - 参数名限定 `[A-Za-z_][A-Za-z0-9_]*`（parse_params 校验）。

use std::collections::BTreeMap;

use anyhow::{Context, Result};

/// 模板参数定义（params_json 数组元素）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TemplateParam {
    /// 占位符名（`{name}` 中的 name）。
    pub name: String,
    /// 默认值（用户未填时使用）。
    #[serde(default)]
    pub default: Option<String>,
    /// 是否必填（必填且无值 → 渲染报错）。
    #[serde(default)]
    pub required: bool,
}

/// 参数名合法性：首字符字母或 `_`，其余字母数字或 `_`。
fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 解析 params_json（None/空串 → 空列表；非法 JSON / 非法参数名 → Err）。
pub fn parse_params(params_json: Option<&str>) -> Result<Vec<TemplateParam>> {
    let Some(s) = params_json.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Vec::new());
    };
    let list: Vec<TemplateParam> =
        serde_json::from_str(s).with_context(|| format!("params_json 不是合法 JSON 数组：{s}"))?;
    for p in &list {
        anyhow::ensure!(
            valid_name(&p.name) && !p.name.is_empty(),
            "非法参数名：{:?}（限定 [A-Za-z_][A-Za-z0-9_]*）",
            p.name
        );
    }
    Ok(list)
}

/// 渲染模板：`{name}` → 参数值（用户值 > default；必填缺失 → Err）。
///
/// `values` 为用户填写的参数值（name → value）。替换时跳过 `$` 紧邻的占位符
/// （shell 变量保护）；未定义占位符原样保留。
pub fn render_template(
    body: &str,
    params: &[TemplateParam],
    values: &BTreeMap<String, String>,
) -> Result<String> {
    // 1. 解析每个参数的最终值
    let mut missing: Vec<&str> = Vec::new();
    let mut resolved: Vec<(&str, String)> = Vec::with_capacity(params.len());
    for p in params {
        let v = values
            .get(&p.name)
            .map(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .or(p.default.as_deref());
        match v {
            Some(v) => resolved.push((p.name.as_str(), v.to_string())),
            None => {
                if p.required {
                    missing.push(p.name.as_str());
                } else {
                    resolved.push((p.name.as_str(), String::new()));
                }
            }
        }
    }
    anyhow::ensure!(
        missing.is_empty(),
        "缺少必填参数：{}",
        missing
            .iter()
            .map(|s| format!("{{{s}}}"))
            .collect::<Vec<_>>()
            .join("、")
    );

    // 2. 扫描替换：`{name}` 且前一字符非 `$` 且 name 已定义 → 替换
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            if let Some(rel) = chars[i + 1..].iter().position(|&c| c == '}') {
                let name: String = chars[i + 1..i + 1 + rel].iter().collect();
                let dollar_guard = i > 0 && chars[i - 1] == '$';
                if !dollar_guard {
                    if let Some((_, v)) = resolved.iter().find(|(n, _)| *n == name) {
                        out.push_str(v);
                        i = i + 1 + rel + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Ok(out)
}

/// 一步式：解析 params_json + 渲染（run_template 用）。
pub fn prepare(
    body: &str,
    params_json: Option<&str>,
    values: &BTreeMap<String, String>,
) -> Result<String> {
    let params = parse_params(params_json)?;
    render_template(body, &params, values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vals(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn parse_params_empty_and_none() {
        assert_eq!(parse_params(None).unwrap(), vec![]);
        assert_eq!(parse_params(Some("  ")).unwrap(), vec![]);
    }

    #[test]
    fn parse_params_valid() {
        let p = parse_params(Some(r#"[{"name":"mount","default":"/","required":true}]"#)).unwrap();
        assert_eq!(
            p,
            vec![TemplateParam {
                name: "mount".into(),
                default: Some("/".into()),
                required: true
            }]
        );
    }

    #[test]
    fn parse_params_invalid_json_and_names() {
        assert!(parse_params(Some("not json")).is_err());
        assert!(parse_params(Some(r#"[{"name":"1bad"}]"#)).is_err());
        assert!(parse_params(Some(r#"[{"name":"has space"}]"#)).is_err());
        assert!(parse_params(Some(r#"[{"name":""}]"#)).is_err());
    }

    #[test]
    fn simple_substitution_with_default() {
        let params = parse_params(Some(r#"[{"name":"mount","default":"/"}]"#)).unwrap();
        let out = render_template("df -h {mount}", &params, &vals(&[])).unwrap();
        assert_eq!(out, "df -h /");
    }

    #[test]
    fn user_value_overrides_default() {
        let params = parse_params(Some(r#"[{"name":"mount","default":"/"}]"#)).unwrap();
        let out = render_template("df -h {mount}", &params, &vals(&[("mount", "/data")])).unwrap();
        assert_eq!(out, "df -h /data");
    }

    #[test]
    fn missing_required_errors() {
        let params = parse_params(Some(r#"[{"name":"host","required":true},{"name":"n","required":true}]"#)).unwrap();
        let e = render_template("ssh {host} -n {n}", &params, &vals(&[("host", "a")])).unwrap_err();
        let msg = format!("{e:#}");
        assert!(msg.contains("host") == false, "已填的 host 不应出现在缺失列表：{msg}");
        assert!(msg.contains("{n}"), "缺失参数应列出：{msg}");
    }

    #[test]
    fn missing_optional_without_default_becomes_empty() {
        let params = parse_params(Some(r#"[{"name":"opt"}]"#)).unwrap();
        let out = render_template("cmd {opt} end", &params, &vals(&[])).unwrap();
        assert_eq!(out, "cmd  end");
    }

    #[test]
    fn dollar_guard_protects_shell_vars() {
        // 参数名 HOME 不得误伤 ${HOME}
        let params = parse_params(Some(r#"[{"name":"HOME","default":"/root"}]"#)).unwrap();
        let out = render_template("echo ${HOME} {HOME}", &params, &vals(&[])).unwrap();
        assert_eq!(out, "echo ${HOME} /root");
        // 未带 $ 的同名占位符仍替换
        let out2 = render_template("cd {HOME}", &params, &vals(&[])).unwrap();
        assert_eq!(out2, "cd /root");
    }

    #[test]
    fn special_chars_in_value_literal() {
        let params = parse_params(Some(r#"[{"name":"q"}]"#)).unwrap();
        let out = render_template(
            r#"grep {q} /var/log/syslog"#,
            &params,
            &vals(&[("q", r#"'two words' `id` $x "d""#)]),
        )
        .unwrap();
        assert_eq!(
            out,
            r#"grep 'two words' `id` $x "d" /var/log/syslog"#
        );
    }

    #[test]
    fn repeated_placeholder_all_replaced() {
        let params = parse_params(Some(r#"[{"name":"p"}]"#)).unwrap();
        let out = render_template("cp {p} /tmp/{p} && ls {p}", &params, &vals(&[("p", "a.txt")])).unwrap();
        assert_eq!(out, "cp a.txt /tmp/a.txt && ls a.txt");
    }

    #[test]
    fn undefined_placeholder_kept() {
        let params = parse_params(Some(r#"[{"name":"known"}]"#)).unwrap();
        let out = render_template("{known} {unknown} ${SHELL}", &params, &vals(&[("known", "K")])).unwrap();
        assert_eq!(out, "K {unknown} ${SHELL}");
    }

    #[test]
    fn prepare_end_to_end() {
        let body = "tail -n {lines} {path}";
        let pj = Some(r#"[{"name":"lines","default":"100"},{"name":"path","required":true}]"#);
        let out = prepare(body, pj, &vals(&[("path", "/var/log/app.log")])).unwrap();
        assert_eq!(out, "tail -n 100 /var/log/app.log");
        assert!(prepare(body, pj, &vals(&[])).is_err());
    }

    #[test]
    fn brace_without_close_kept_literal() {
        let params = parse_params(Some(r#"[{"name":"x"}]"#)).unwrap();
        let out = render_template("echo {x and {y}", &params, &vals(&[("x", "1")])).unwrap();
        // `{x and {y}`：首个 `{` 后找不到匹配 `}` 前无定义名 → 原样
        assert_eq!(out, "echo {x and {y}");
    }
}