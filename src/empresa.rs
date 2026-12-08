//! PCRemoto (08/12/2026): o app é um só, genérico, mas o link que sai do chamado entrega o mesmo
//! executável com o nome da empresa (`PCRemoto-Cibox.exe`, `PCRemoto-MEDAL.exe`,
//! `PCRemoto-Cross.exe`). O empacotador repassa esse nome em `RUSTDESK_APPNAME`; aqui ele vira a
//! opção `pcremoto-empresa`, guardada na configuração do usuário, de onde saem o símbolo pequeno
//! da empresa na tela inicial e o grupo de dispositivos enviado ao console no primeiro registro.
//! O nome do programa continua sempre PCRemoto. Quem renomear o arquivo só muda o grupo inicial,
//! que o admin corrige no console.

use hbb_common::config::Config;

pub const OPCAO: &str = "pcremoto-empresa";

/// (chave guardada, nome do grupo de dispositivos no console)
const EMPRESAS: [(&str, &str); 3] = [("cibox", "Cibox"), ("medal", "MEDAL"), ("cross", "Cross")];

/// Empresa pelo nome do arquivo: `PCRemoto-<empresa>` no começo, sem diferenciar maiúsculas,
/// seguido de fim, ponto, espaço ou parêntese (o navegador acrescenta " (1)" em cópias).
pub fn do_nome(nome: &str) -> Option<&'static str> {
    let base = nome.rsplit(['\\', '/']).next().unwrap_or(nome).to_ascii_lowercase();
    let resto = base.strip_prefix("pcremoto-")?;
    EMPRESAS.iter().map(|(k, _)| *k).find(|k| {
        resto.starts_with(k)
            && resto[k.len()..]
                .chars()
                .next()
                .map_or(true, |c| c == '.' || c == ' ' || c == '(' || c == '_')
    })
}

/// Lê o nome do executável baixado e guarda a empresa (uma vez; o valor persiste na cópia
/// instalada, que já não tem o nome da empresa).
pub fn registrar_do_executavel() {
    let nome = std::env::var(crate::common::PORTABLE_APPNAME_RUNTIME_ENV_KEY)
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        });
    if let Some(chave) = nome.as_deref().and_then(do_nome) {
        if Config::get_option(OPCAO) != chave {
            hbb_common::log::info!("PCRemoto: empresa {chave} pelo nome do executável");
            Config::set_option(OPCAO.to_owned(), chave.to_owned());
        }
    }
}

/// A empresa guardada, se for uma das conhecidas.
pub fn atual() -> Option<&'static str> {
    let v = Config::get_option(OPCAO);
    EMPRESAS.iter().map(|(k, _)| *k).find(|k| *k == v)
}

/// O grupo de dispositivos da empresa guardada (Cibox, MEDAL, Cross).
pub fn grupo() -> Option<&'static str> {
    let k = atual()?;
    EMPRESAS.iter().find(|(c, _)| *c == k).map(|(_, g)| *g)
}

#[cfg(test)]
mod tests {
    use super::do_nome;

    #[test]
    fn empresa_pelo_nome_do_arquivo() {
        assert_eq!(do_nome("PCRemoto-Cibox.exe"), Some("cibox"));
        assert_eq!(do_nome("pcremoto-MEDAL.exe"), Some("medal"));
        assert_eq!(do_nome(r"C:\Users\x\Downloads\PCRemoto-Cross (1).exe"), Some("cross"));
        assert_eq!(do_nome("PCRemoto-Cross"), Some("cross"));
        assert_eq!(do_nome("PCRemoto.exe"), None);
        assert_eq!(do_nome("PCRemoto-Ciboxx.exe"), None);
        assert_eq!(do_nome("Outro-Cibox.exe"), None);
        assert_eq!(do_nome("PCRemoto-Novos.exe"), None);
    }
}
