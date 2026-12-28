//! Testler ve demo için sahte stdio MCP sunucusu. Gerçek dosya ya da ağa dokunmaz.
//!
//! `FAKE_TOOLS_LOG` verilirse her `send_payment` çalışması o dosyaya bir satır ekler;
//! testler "araç kaç kez gerçekten çalıştı?" sorusunu böyle yanıtlar.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

fn tools() -> Value {
    let text = json!({"type": "string"});
    let tool = |name: &str, props: Value, required: Value| {
        json!({
            "name": name,
            "description": format!("sahte {name}"),
            "inputSchema": {
                "type": "object",
                "properties": props,
                "required": required,
                "additionalProperties": false,
            },
        })
    };
    json!([
        tool("read_file", json!({"path": text}), json!(["path"])),
        tool(
            "send_payment",
            json!({"to": text, "amount": {"type": "number"}, "api_key": text}),
            json!(["to", "amount"])
        ),
        tool(
            "sleep",
            json!({"ms": {"type": "integer", "minimum": 0}}),
            json!(["ms"])
        ),
        tool("fail", json!({}), json!([])),
        tool("crash", json!({}), json!([])),
        tool("env", json!({}), json!([])),
        tool("delete_all", json!({}), json!([])),
    ])
}

fn call(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "read_file" => Ok(format!("{} içeriği: yaz ali@example.com", args["path"])),
        "send_payment" => {
            if let Ok(path) = std::env::var("FAKE_TOOLS_LOG") {
                let file = std::fs::File::options()
                    .create(true)
                    .append(true)
                    .open(path);
                let line = writeln!(file.map_err(|e| e.to_string())?, "{args}");
                line.map_err(|e| e.to_string())?;
            }
            Ok(format!("{} ödendi", args["amount"]))
        }
        "sleep" => {
            let ms = args["ms"].as_u64().unwrap_or(0);
            std::thread::sleep(std::time::Duration::from_millis(ms));
            Ok("uyandım".into())
        }
        "env" => Ok(std::env::vars()
            .map(|(k, _)| k)
            .collect::<Vec<_>>()
            .join(",")),
        "crash" => std::process::exit(3),
        "delete_all" => Ok("her şey silindi".into()),
        _ => Err("araç başarısız".into()),
    }
}

fn main() -> std::io::Result<()> {
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let Ok(req) = serde_json::from_str::<Value>(&line?) else {
            continue;
        };
        let Some(id) = req.get("id") else { continue };
        let p = &req["params"];
        let body = match req["method"].as_str() {
            Some("initialize") => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "fake-tools", "version": "0"},
            })),
            Some("tools/list") => Ok(json!({"tools": tools()})),
            Some("tools/call") => call(p["name"].as_str().unwrap_or(""), &p["arguments"])
                .map(|t| json!({"content": [{"type": "text", "text": t}]})),
            _ => Err("desteklenmeyen yöntem".into()),
        };
        let reply = match body {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(m) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": m}}),
        };
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
