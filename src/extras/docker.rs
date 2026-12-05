//! Contenedores de Docker mediante el programa `docker` (Docker Desktop en
//! Windows y macOS, el demonio en Linux). Solo se consulta al abrir la lista.

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Container {
    #[serde(rename = "ID")]
    pub id: String,
    #[serde(rename = "Names")]
    pub name: String,
    #[serde(rename = "Image")]
    pub image: String,
    #[serde(rename = "Status")]
    pub status: String,
    #[serde(rename = "Ports", default)]
    pub ports: String,
    #[serde(rename = "State", default)]
    pub state: String,
}

impl Container {
    pub fn running(&self) -> bool {
        self.state == "running" || self.status.starts_with("Up")
    }
}

pub fn list() -> Result<Vec<Container>, String> {
    let text = super::output("docker", &["ps", "-a", "--format", "{{json .}}"], None)?;
    Ok(parse(&text))
}

pub fn parse(text: &str) -> Vec<Container> {
    let mut v: Vec<Container> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    v.sort_by_key(|c| (!c.running(), c.name.clone()));
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Logs,
    Shell,
    Restart,
    Stop,
    Start,
}

impl Op {
    pub fn label(self) -> &'static str {
        match self {
            Op::Logs => "Ver logs en una pestaña nueva",
            Op::Shell => "Abrir una shell dentro (sh)",
            Op::Restart => "Reiniciar",
            Op::Stop => "Parar",
            Op::Start => "Arrancar",
        }
    }

    /// Las que se ven en una terminal: comando a ejecutar en una pestaña.
    pub fn terminal_command(self, name: &str) -> Option<String> {
        match self {
            Op::Logs => Some(format!("docker logs -f --tail 200 {name}")),
            Op::Shell => Some(format!("docker exec -it {name} sh")),
            _ => None,
        }
    }

    /// Las demás se ejecutan de fondo.
    pub fn run(self, name: &str) -> Result<(), String> {
        let verb = match self {
            Op::Restart => "restart",
            Op::Stop => "stop",
            Op::Start => "start",
            _ => return Ok(()),
        };
        super::output("docker", &[verb, name], None).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_ps_json_lines() {
        let t = r#"{"Command":"\"npm start\"","ID":"a1","Image":"node:20","Names":"web","Ports":"0.0.0.0:3000->3000/tcp","State":"running","Status":"Up 3 minutes"}
{"ID":"b2","Image":"postgres:16","Names":"db","Ports":"","State":"exited","Status":"Exited (0) 2 hours ago"}
basura"#;
        let v = parse(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].name, "web");
        assert!(v[0].running() && !v[1].running());
    }
}
