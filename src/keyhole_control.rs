use crate::catalog::{Catalog, Model};
use getrandom::fill;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub data: PathBuf,
    pub catalog: PathBuf,
    pub config: PathBuf,
    pub models: PathBuf,
    pub engine: PathBuf,
    pub warm: PathBuf,
    pub run: PathBuf,
}

impl Paths {
    pub fn resolve() -> Result<Self, String> {
        let root = env_path(&["KEYHOLE_CONTROL_ROOT", "KEYHOLE_ROOT"]);
        let data = if let Some(path) = env_path(&["KEYHOLE_CONTROL_DATA"]) {
            path
        } else if let Some(path) = env_path(&["XDG_DATA_HOME"]) {
            path.join("keyhole-control")
        } else {
            let home = env_path(&["HOME"]).ok_or_else(|| {
                "HOME is not set; set KEYHOLE_CONTROL_DATA or XDG_DATA_HOME".to_string()
            })?;
            home.join(".local/share/keyhole-control")
        };
        let models = env_path(&["KEYHOLE_CONTROL_MODELS", "KEYHOLE_MODELS"]).unwrap_or_else(|| {
            root.as_ref()
                .map(|path| path.join("models"))
                .unwrap_or_else(|| data.join("models"))
        });
        let engine = env_path(&["KEYHOLE_CONTROL_ENGINE", "KEYHOLE_ENGINE"]).unwrap_or_else(|| {
            root.as_ref()
                .map(|path| path.join("engine/target/release/keyhole-engine"))
                .unwrap_or_else(|| data.join("bin/keyhole-engine"))
        });
        let warm = env_path(&["KEYHOLE_CONTROL_WARM", "KEYHOLE_WARM"]).unwrap_or_else(|| {
            root.as_ref()
                .map(|path| path.join("engine/fixtures/nemo-warm-1200.bin"))
                .unwrap_or_else(|| data.join("fixtures/nemo-warm-1200.bin"))
        });
        let catalog =
            env_path(&["KEYHOLE_CONTROL_MODELS_TOML"]).unwrap_or_else(|| data.join("models.toml"));
        let config =
            env_path(&["KEYHOLE_CONTROL_CONFIG"]).unwrap_or_else(|| data.join("config.toml"));
        Ok(Self {
            run: data.join("run"),
            data,
            catalog,
            config,
            models,
            engine,
            warm,
        })
    }

    pub fn ensure(&self) -> Result<(), String> {
        for directory in [&self.data, &self.models, &self.run] {
            fs::create_dir_all(directory)
                .map_err(|error| format!("could not create {}: {error}", directory.display()))?;
        }
        for directory in [self.data.join("logs"), self.data.join("crashes")] {
            fs::create_dir_all(&directory)
                .map_err(|error| format!("could not create {}: {error}", directory.display()))?;
        }
        Ok(())
    }
}

fn env_path(names: &[&str]) -> Option<PathBuf> {
    names.iter().find_map(|name| {
        env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    })
}

pub fn parse_context(value: &str) -> Result<u64, String> {
    let (number, multiplier) = if let Some(number) = value.strip_suffix(['k', 'K']) {
        (number, 1024_u64)
    } else if let Some(number) = value.strip_suffix(['m', 'M']) {
        (number, 1024_u64 * 1024)
    } else if let Some(number) = value.strip_suffix(['g', 'G']) {
        (number, 1024_u64 * 1024 * 1024)
    } else {
        (value, 1_u64)
    };
    let number = number
        .parse::<u64>()
        .map_err(|_| format!("invalid context '{value}'; use a number or a K suffix"))?;
    let context = number
        .checked_mul(multiplier)
        .ok_or_else(|| format!("context '{value}' is too large"))?;
    if context == 0 {
        return Err("context must be greater than zero".to_string());
    }
    Ok(context)
}

fn generate_api_key() -> Result<String, String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0_u8; 24];
    fill(&mut bytes).map_err(|error| format!("could not generate LAN API key: {error}"))?;
    let mut key = String::with_capacity(32);
    for chunk in bytes.chunks_exact(3) {
        let value = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        for shift in [18_u32, 12, 6, 0] {
            key.push(ALPHABET[((value >> shift) & 0x3f) as usize] as char);
        }
    }
    Ok(key)
}

fn validate_api_key(value: &str) -> Result<(), String> {
    if value.len() < 16 || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("--api-key must contain at least 16 ASCII graphic characters".to_string());
    }
    Ok(())
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Config {
    lan_key: Option<String>,
    port: Option<u16>,
    context: Option<u64>,
    faster_reading: Option<bool>,
    park: Option<String>,
}

fn read_config(path: &Path) -> Result<toml::Table, String> {
    match fs::read_to_string(path) {
        Ok(source) => toml::from_str(&source)
            .map_err(|error| format!("could not parse {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

fn load_config(path: &Path) -> Result<Config, String> {
    let table = read_config(path)?;
    let mut config = Config::default();

    if let Some(value) = table.get("lan_key") {
        let key = value
            .as_str()
            .ok_or_else(|| format!("lan_key in {} must be a string", path.display()))?;
        validate_api_key(key)
            .map_err(|error| format!("invalid lan_key in {}: {error}", path.display()))?;
        config.lan_key = Some(key.to_string());
    }
    if let Some(value) = table.get("port") {
        let port = value
            .as_integer()
            .and_then(|value| u16::try_from(value).ok())
            .ok_or_else(|| {
                format!(
                    "port in {} must be an integer from 0 to 65535",
                    path.display()
                )
            })?;
        config.port = Some(port);
    }
    if let Some(value) = table.get("context") {
        let context = match value {
            toml::Value::Integer(value) => u64::try_from(*value).ok().filter(|value| *value > 0),
            toml::Value::String(value) => parse_context(value).ok(),
            _ => None,
        }
        .ok_or_else(|| {
            format!(
                "context in {} must be a positive integer or context string",
                path.display()
            )
        })?;
        config.context = Some(context);
    }
    if let Some(value) = table.get("faster_reading") {
        config.faster_reading =
            Some(value.as_bool().ok_or_else(|| {
                format!("faster_reading in {} must be a boolean", path.display())
            })?);
    }
    if let Some(value) = table.get("park") {
        let park = match value {
            toml::Value::String(value) => Some(value.clone()),
            toml::Value::Integer(value) => Some(value.to_string()),
            _ => None,
        }
        .ok_or_else(|| format!("park in {} must be a string or integer", path.display()))?;
        config.park = Some(park);
    }

    Ok(config)
}

fn write_config(path: &Path, table: &toml::Table) -> Result<(), String> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    let source = toml::to_string(table)
        .map_err(|error| format!("could not serialize {}: {error}", path.display()))?;
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| format!("could not open {}: {error}", path.display()))?;
    file.write_all(source.as_bytes())
        .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("could not set permissions on {}: {error}", path.display()))?;
    }
    Ok(())
}

fn save_lan_key(path: &Path, key: &str) -> Result<(), String> {
    validate_api_key(key)?;
    let mut table = read_config(path)?;
    table.insert("lan_key".to_string(), toml::Value::String(key.to_string()));
    write_config(path, &table)
}

fn parse_addresses(value: &str) -> Result<String, String> {
    if value.trim().is_empty() {
        return Err("--lan-filter needs at least one IPv4 or IPv6 address".to_string());
    }
    let mut addresses: Vec<IpAddr> = Vec::new();
    for part in value.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err("--lan-filter contains an empty address".to_string());
        }
        let address = part.parse::<IpAddr>().map_err(|_| {
            format!("invalid LAN address '{part}'; use IPv4 or IPv6 addresses separated by commas")
        })?;
        if address.is_unspecified() {
            return Err(format!("LAN address '{part}' must be a specific address"));
        }
        if !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    Ok(addresses
        .iter()
        .map(|address| address.to_string())
        .collect::<Vec<_>>()
        .join(","))
}

fn finish_lan_options(options: &mut LaunchOptions) -> Result<(), String> {
    options.address = options
        .address
        .as_deref()
        .map(parse_addresses)
        .transpose()?;
    if let Some(value) = &options.api_key {
        validate_api_key(value)?;
    }
    if options.lan && options.api_key.is_none() {
        options.api_key = Some(generate_api_key()?);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    pub paths: Paths,
    pub context: u64,
    pub ram_gb: Option<String>,
    pub port: u16,
    pub lan: bool,
    pub address: Option<String>,
    pub api_key: Option<String>,
    pub head: bool,
    pub vision: bool,
    pub faster_reading: bool,
    pub spare_gb: String,
    pub sampling: String,
    pub park: String,
}

impl LaunchOptions {
    fn from_env(paths: Paths, config: &Config) -> Self {
        let context = env::var("KEYHOLE_CTX")
            .ok()
            .and_then(|value| parse_context(&value).ok())
            .or(config.context)
            .unwrap_or(32_768);
        let ram_gb = env::var("KEYHOLE_RAM_GB").ok();
        let port = env::var("KEYHOLE_PORT")
            .ok()
            .and_then(|value| value.parse().ok())
            .or(config.port)
            .unwrap_or(8080);
        let address = env::var("KEYHOLE_LAN_AT")
            .ok()
            .filter(|value| !value.is_empty());
        let api_key = env::var("KEYHOLE_LAN_KEY")
            .ok()
            .filter(|value| !value.is_empty());
        let lan = api_key.is_some();
        let head = env::var("KEYHOLE_HEAD")
            .map(|value| value != "0")
            .unwrap_or(true);
        let vision = env::var("KEYHOLE_VISION")
            .map(|value| value != "0")
            .unwrap_or(true);
        let faster_reading = env::var("KEYHOLE_READ16")
            .ok()
            .map(|value| value != "0")
            .or(config.faster_reading)
            .unwrap_or(true);
        let spare_gb = env::var("KEYHOLE_SPARE_GB").unwrap_or_else(|_| "0.6".to_string());
        let sampling = env::var("KEYHOLE_SAMPLING").unwrap_or_else(|_| "model".to_string());
        let park = env::var("KEYHOLE_PARK")
            .ok()
            .or_else(|| config.park.clone())
            .unwrap_or_else(|| "2".to_string());
        Self {
            paths,
            context,
            ram_gb,
            port,
            lan,
            address,
            api_key,
            head,
            vision,
            faster_reading,
            spare_gb,
            sampling,
            park,
        }
    }
}

fn apply_config_lan_key(options: &mut LaunchOptions, config: &Config) {
    if options.api_key.is_none() && options.lan {
        options.api_key = config.lan_key.clone();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub stop_dir: PathBuf,
    pub model_path: PathBuf,
    pub warm_path: PathBuf,
}

pub fn planned_launch_with_hardware(
    model: &Model,
    options: &LaunchOptions,
    hardware: Option<&crate::fit::Hardware>,
) -> Launch {
    let ram_gb = options
        .ram_gb
        .clone()
        .or_else(|| {
            hardware
                .and_then(|hardware| crate::fit::fit_nemo(model, options.context, hardware))
                .map(|result| result.ram_gb.to_string())
        })
        .unwrap_or_else(|| "24".to_string());
    let model_path = model
        .directory(&options.paths.models)
        .join(model.shards[0].name.as_str());
    let warm_path = options.paths.warm.clone();
    let mut args = vec![
        "serve".to_string(),
        model_path.to_string_lossy().into_owned(),
        warm_path.to_string_lossy().into_owned(),
        "--ctx".to_string(),
        options.context.to_string(),
        "--ram-gb".to_string(),
        ram_gb,
    ];
    if options.head {
        if let Some(extra) = &model.head {
            let head = extra.local_path(&options.paths.models);
            if head.is_file() {
                args.push("--head".to_string());
                args.push(head.to_string_lossy().into_owned());
            }
        }
    }
    if options.vision {
        if let Some(extra) = &model.vision {
            let vision = extra.local_path(&options.paths.models);
            if vision.is_file() {
                args.push("--vision".to_string());
                args.push(vision.to_string_lossy().into_owned());
            }
        }
    }
    args.push("--port".to_string());
    args.push(options.port.to_string());
    let mut environment = BTreeMap::new();
    environment.insert("KEYHOLE_SPARE_GB".to_string(), options.spare_gb.clone());
    environment.insert("KEYHOLE_SAMPLING".to_string(), options.sampling.clone());
    environment.insert("KEYHOLE_PARK".to_string(), options.park.clone());
    environment.insert(
        "KEYHOLE_READ16".to_string(),
        if options.faster_reading { "1" } else { "0" }.to_string(),
    );
    if let Some(address) = &options.address {
        environment.insert("KEYHOLE_LAN_AT".to_string(), address.clone());
    }
    if let Some(api_key) = &options.api_key {
        environment.insert("KEYHOLE_LAN_KEY".to_string(), api_key.clone());
    }
    Launch {
        program: options.paths.engine.clone(),
        args,
        env: environment,
        stop_dir: options.paths.run.clone(),
        model_path,
        warm_path,
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MissingAssets {
    pub model_shards: Vec<PathBuf>,
    pub engine: bool,
    pub warmup: bool,
}

pub fn missing_launch_assets(
    model: &Model,
    options: &LaunchOptions,
    launch: &Launch,
) -> MissingAssets {
    let model_shards = model
        .shards
        .iter()
        .filter(|shard| {
            !model
                .directory(&options.paths.models)
                .join(shard.name.as_str())
                .is_file()
        })
        .map(|shard| {
            model
                .directory(&options.paths.models)
                .join(shard.name.as_str())
        })
        .collect();
    MissingAssets {
        model_shards,
        engine: launch.program.components().count() > 1 && !launch.program.is_file(),
        warmup: !launch.warm_path.is_file(),
    }
}

pub fn validate_launch(
    model: &Model,
    options: &LaunchOptions,
    launch: &Launch,
) -> Result<(), String> {
    let missing = missing_launch_assets(model, options, launch);
    if missing.model_shards.is_empty() && !missing.engine && !missing.warmup {
        return Ok(());
    }

    let mut message = String::from("Missing required assets:");
    for path in missing.model_shards {
        message.push_str(&format!(
            "\n  - model shard {} is missing; run 'keyhole-control pull {}' or place it in the models directory",
            path.display(),
            model.id
        ));
    }
    if missing.engine {
        message.push_str(&format!(
            "\n  - keyhole-engine {} is missing; download it with 'keyhole-control engine download', or set KEYHOLE_CONTROL_ENGINE to an existing executable",
            launch.program.display()
        ));
    }
    if missing.warmup {
        message.push_str(&format!(
            "\n  - warm-up fixture {} is missing; download it with the engine using 'keyhole-control engine download', or set KEYHOLE_CONTROL_WARM to an existing fixture",
            launch.warm_path.display()
        ));
    }
    Err(message)
}

fn take_value(args: &[String], index: &mut usize) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{} needs a value", args[*index - 1]))
}

pub fn parse_launch_args(args: &[String]) -> Result<(String, LaunchOptions), String> {
    let model_id = args
        .first()
        .ok_or_else(|| "a model id is required; use 'keyhole-control list'".to_string())?;
    let mut context = None;
    let mut ram_gb = None;
    let mut port = None;
    let mut lan_from_cli = false;
    let mut address = None;
    let mut api_key = None;
    let mut head = None;
    let mut vision = None;
    let mut faster_reading = None;
    let mut spare_gb = None;
    let mut sampling = None;
    let mut park = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--ctx" => context = Some(parse_context(&take_value(args, &mut index)?)?),
            "--ram-gb" => ram_gb = Some(take_value(args, &mut index)?),
            "--port" => {
                port = Some(
                    take_value(args, &mut index)?
                        .parse()
                        .map_err(|_| "--port must be a number from 0 to 65535".to_string())?,
                )
            }
            "--lan" => lan_from_cli = true,
            "--lan-filter" => address = Some(take_value(args, &mut index)?),
            "--api-key" => api_key = Some(take_value(args, &mut index)?),
            "--head" => head = Some(true),
            "--no-head" => head = Some(false),
            "--vision" => vision = Some(true),
            "--no-vision" => vision = Some(false),
            "--faster-reading" => faster_reading = Some(true),
            "--no-faster-reading" => faster_reading = Some(false),
            "--spare-gb" => spare_gb = Some(take_value(args, &mut index)?),
            "--sampling" => sampling = Some(take_value(args, &mut index)?),
            "--park" => park = Some(take_value(args, &mut index)?),
            option => return Err(format!("unknown option '{option}'")),
        }
        index += 1;
    }
    let paths = Paths::resolve()?;
    let config = load_config(&paths.config)?;
    let mut options = LaunchOptions::from_env(paths, &config);
    if let Some(value) = context {
        options.context = value;
    }
    if let Some(value) = ram_gb {
        options.ram_gb = Some(value);
    }
    if let Some(value) = port {
        options.port = value;
    }
    if let Some(value) = address {
        options.address = Some(value);
    }
    if lan_from_cli || api_key.is_some() {
        options.lan = true;
    }
    if let Some(value) = api_key {
        options.api_key = Some(value);
    }
    if let Some(value) = head {
        options.head = value;
    }
    if let Some(value) = vision {
        options.vision = value;
    }
    if let Some(value) = faster_reading {
        options.faster_reading = value;
    }
    if let Some(value) = spare_gb {
        options.spare_gb = value;
    }
    if let Some(value) = sampling {
        options.sampling = value;
    }
    if let Some(value) = park {
        options.park = value;
    }
    apply_config_lan_key(&mut options, &config);
    let generate_key = options.lan && options.api_key.is_none();
    finish_lan_options(&mut options)?;
    if generate_key {
        let key = options
            .api_key
            .as_deref()
            .ok_or_else(|| "could not generate LAN API key".to_string())?;
        save_lan_key(&options.paths.config, key)?;
    }
    Ok((model_id.clone(), options))
}

fn format_list(catalog: &Catalog) -> String {
    let rows = catalog
        .models()
        .iter()
        .map(|model| {
            (
                model.id.clone(),
                format!(
                    "{:.1} GiB",
                    model.total_size() as f64 / 1024.0 / 1024.0 / 1024.0
                ),
                model.shards.len().to_string(),
            )
        })
        .collect::<Vec<_>>();
    let id_width = rows
        .iter()
        .map(|row| row.0.len())
        .max()
        .unwrap_or(0)
        .max("MODEL".len());
    let size_width = rows
        .iter()
        .map(|row| row.1.len())
        .max()
        .unwrap_or(0)
        .max("SIZE".len());
    let shards_width = rows
        .iter()
        .map(|row| row.2.len())
        .max()
        .unwrap_or(0)
        .max("SHARDS".len());

    let mut lines = vec![format!(
        "{:<id_width$}  {:>size_width$}  {:>shards_width$}",
        "MODEL", "SIZE", "SHARDS"
    )];
    for (id, size, shards) in rows {
        lines.push(format!(
            "{:<id_width$}  {:>size_width$}  {:>shards_width$}",
            id, size, shards
        ));
    }
    lines.join("\n")
}

pub fn print_list(catalog: &Catalog) {
    println!("{}", format_list(catalog));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("keyhole-control-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn test_paths() -> Paths {
        Paths {
            data: PathBuf::from("/tmp/keyhole-control-test"),
            catalog: PathBuf::from("/tmp/keyhole-control-test/models.toml"),
            config: PathBuf::from("/tmp/keyhole-control-test/config.toml"),
            models: PathBuf::from("/tmp/keyhole-control-test/models"),
            engine: PathBuf::from("/tmp/keyhole-control-test/bin/keyhole-engine"),
            warm: PathBuf::from("/tmp/keyhole-control-test/fixtures/nemo-warm-1200.bin"),
            run: PathBuf::from("/tmp/keyhole-control-test/run"),
        }
    }

    fn test_options() -> LaunchOptions {
        LaunchOptions {
            paths: test_paths(),
            context: 32_768,
            ram_gb: None,
            port: 8080,
            lan: false,
            address: None,
            api_key: None,
            head: true,
            vision: true,
            faster_reading: true,
            spare_gb: "0.6".to_string(),
            sampling: "model".to_string(),
            park: "2".to_string(),
        }
    }

    #[test]
    fn list_output_is_aligned_and_omits_urls() {
        let catalog = Catalog::parse(
            r#"[[models]]
id = "short"
file_id = "short"
folder = "short"
repo = "example/short"
revision = "one"
[[models.shards]]
name = "short.gguf"
size = 1073741824
sha256 = "abc"
[[models]]
id = "long-model"
file_id = "long"
folder = "long"
repo = "example/long"
revision = "two"
[[models.shards]]
name = "long-1.gguf"
size = 1073741824
sha256 = "def"
[[models.shards]]
name = "long-2.gguf"
size = 1073741824
sha256 = "ghi"
"#,
        )
        .unwrap();

        let output = format_list(&catalog);
        assert_eq!(
            output,
            "MODEL          SIZE  SHARDS\nshort       1.0 GiB       1\nlong-model  2.0 GiB       2"
        );
        assert!(!output.contains("https://"));
        assert!(!output.contains("example/"));
    }

    #[test]
    fn context_accepts_k_suffix() {
        assert_eq!(parse_context("128k").unwrap(), 131_072);
        assert_eq!(parse_context("32768").unwrap(), 32_768);
        assert!(parse_context("0").is_err());
    }

    #[test]
    fn launch_uses_nemo_defaults() {
        let paths = Paths {
            data: PathBuf::from("/tmp/keyhole-control-test"),
            catalog: PathBuf::from("/tmp/keyhole-control-test/models.toml"),
            config: PathBuf::from("/tmp/keyhole-control-test/config.toml"),
            models: PathBuf::from("/tmp/keyhole-control-test/models"),
            engine: PathBuf::from("/tmp/keyhole-control-test/bin/keyhole-engine"),
            warm: PathBuf::from("/tmp/keyhole-control-test/fixtures/nemo-warm-1200.bin"),
            run: PathBuf::from("/tmp/keyhole-control-test/run"),
        };
        let options = LaunchOptions::from_env(paths, &Config::default());
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq2xxs").unwrap();
        let launch = planned_launch_with_hardware(model, &options, None);
        assert_eq!(launch.args.first(), Some(&"serve".to_string()));
        assert!(launch.args.contains(&"--ctx".to_string()));
        assert!(launch.args.contains(&"32768".to_string()));
        assert!(launch.args.contains(&"--ram-gb".to_string()));
        assert!(launch.args.contains(&"24".to_string()));
        assert_eq!(launch.env.get("KEYHOLE_PARK"), Some(&"2".to_string()));
        assert_eq!(launch.env.get("KEYHOLE_SPARE_GB"), Some(&"0.6".to_string()));
        assert_eq!(launch.env.get("KEYHOLE_READ16"), Some(&"1".to_string()));
    }

    #[test]
    fn nemo_hardware_fit_regression() {
        let mut options = test_options();
        options.context = 131_072;
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        let hardware = crate::fit::Hardware {
            ram_bytes: 64_816_660_480,
            gpu_bytes: Some(21_458_059_264),
        };
        let launch = planned_launch_with_hardware(model, &options, Some(&hardware));
        let ram = launch
            .args
            .iter()
            .position(|argument| argument == "--ram-gb")
            .map(|index| launch.args[index + 1].as_str())
            .unwrap();
        assert_eq!(ram, "26");
    }

    #[test]
    fn explicit_ram_overrides_hardware_fit() {
        let mut options = test_options();
        options.context = 131_072;
        options.ram_gb = Some("30".to_string());
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        let hardware = crate::fit::Hardware {
            ram_bytes: 64_816_660_480,
            gpu_bytes: Some(21_458_059_264),
        };
        let launch = planned_launch_with_hardware(model, &options, Some(&hardware));
        let index = launch
            .args
            .iter()
            .position(|argument| argument == "--ram-gb")
            .unwrap();
        assert_eq!(launch.args[index + 1], "30");
    }

    #[test]
    fn fast_reading_can_be_disabled() {
        let mut options = test_options();
        options.faster_reading = false;
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq2xxs").unwrap();
        let launch = planned_launch_with_hardware(model, &options, None);
        assert_eq!(launch.env.get("KEYHOLE_READ16"), Some(&"0".to_string()));
    }

    #[test]
    fn park_reaches_engine_environment() {
        let mut options = test_options();
        options.park = "0".to_string();
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq2xxs").unwrap();
        let launch = planned_launch_with_hardware(model, &options, None);
        assert_eq!(launch.env.get("KEYHOLE_PARK"), Some(&"0".to_string()));
    }

    #[test]
    fn lan_addresses_are_validated_and_deduplicated() {
        assert_eq!(
            parse_addresses("192.168.1.20, ::1,192.168.1.20").unwrap(),
            "192.168.1.20,::1"
        );
        assert!(parse_addresses("0.0.0.0").is_err());
        assert!(parse_addresses("localhost").is_err());
        assert!(parse_addresses("192.168.1.20,").is_err());
    }

    #[test]
    fn lan_key_is_generated_and_preserved() {
        let mut options = test_options();
        options.lan = true;
        options.address = Some("192.168.1.20".to_string());
        finish_lan_options(&mut options).unwrap();

        let generated = options.api_key.clone().unwrap();
        assert_eq!(generated.len(), 32);
        assert!(generated
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));

        finish_lan_options(&mut options).unwrap();
        assert_eq!(options.api_key.as_deref(), Some(generated.as_str()));

        options.api_key = Some("explicit-key-1234".to_string());
        finish_lan_options(&mut options).unwrap();
        assert_eq!(options.api_key.as_deref(), Some("explicit-key-1234"));
    }

    #[test]
    fn lan_filter_alone_does_not_enable_lan() {
        let mut options = test_options();
        options.address = Some("192.168.1.20".to_string());
        finish_lan_options(&mut options).unwrap();
        assert!(!options.lan);
        assert_eq!(options.api_key, None);
    }

    #[test]
    fn config_loads_defaults_and_preserves_unknown_keys() {
        let directory = temp_dir("config");
        let path = directory.join("config.toml");
        fs::write(
            &path,
            "port = 9090\ncontext = \"128k\"\nfaster_reading = false\npark = 3\nunknown = \"keep\"\n",
        )
        .unwrap();

        let config = load_config(&path).unwrap();
        assert_eq!(config.port, Some(9090));
        assert_eq!(config.context, Some(131_072));
        assert_eq!(config.faster_reading, Some(false));
        assert_eq!(config.park.as_deref(), Some("3"));

        save_lan_key(&path, "generated-key-1234").unwrap();
        let table = read_config(&path).unwrap();
        assert_eq!(
            table.get("unknown").and_then(|value| value.as_str()),
            Some("keep")
        );
        let config = load_config(&path).unwrap();
        assert_eq!(config.lan_key.as_deref(), Some("generated-key-1234"));

        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn malformed_config_is_rejected() {
        let directory = temp_dir("malformed-config");
        let path = directory.join("config.toml");
        fs::write(&path, "port = [").unwrap();
        assert!(load_config(&path).is_err());
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn config_supplies_launch_defaults() {
        let config = Config {
            lan_key: None,
            port: Some(9090),
            context: Some(131_072),
            faster_reading: Some(false),
            park: Some("4".to_string()),
        };
        let options = LaunchOptions::from_env(test_paths(), &config);
        assert_eq!(options.port, 9090);
        assert_eq!(options.context, 131_072);
        assert!(!options.faster_reading);
        assert_eq!(options.park, "4");
    }

    #[test]
    fn stored_lan_key_is_used_only_for_lan_requests() {
        let mut options = test_options();
        let config = Config {
            lan_key: Some("stored-key-123456".to_string()),
            ..Config::default()
        };

        apply_config_lan_key(&mut options, &config);
        assert_eq!(options.api_key, None);

        options.lan = true;
        options.address = Some("192.168.1.20".to_string());
        apply_config_lan_key(&mut options, &config);
        assert_eq!(options.api_key.as_deref(), Some("stored-key-123456"));

        options.api_key = Some("explicit-key-1234".to_string());
        apply_config_lan_key(&mut options, &config);
        assert_eq!(options.api_key.as_deref(), Some("explicit-key-1234"));
    }

    #[test]
    fn invalid_lan_options_are_rejected() {
        let mut options = test_options();
        options.address = Some("not-an-address".to_string());
        assert!(finish_lan_options(&mut options).is_err());

        let mut options = test_options();
        options.api_key = Some("short key with spaces".to_string());
        assert!(finish_lan_options(&mut options).is_err());
    }

    #[test]
    fn lan_options_reach_engine_environment() {
        let mut options = test_options();
        options.port = 9090;
        options.lan = true;
        options.address = Some("192.168.1.20".to_string());
        options.api_key = Some("explicit-key-1234".to_string());
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq2xxs").unwrap();
        let launch = planned_launch_with_hardware(model, &options, None);

        assert_eq!(
            launch.env.get("KEYHOLE_LAN_AT"),
            Some(&"192.168.1.20".to_string())
        );
        assert_eq!(
            launch.env.get("KEYHOLE_LAN_KEY"),
            Some(&"explicit-key-1234".to_string())
        );
        let port = launch
            .args
            .iter()
            .position(|argument| argument == "--port")
            .unwrap();
        assert_eq!(launch.args[port + 1], "9090");
    }

    #[test]
    fn missing_shard_message_points_to_pull() {
        let directory = temp_dir("missing-shard-message");
        let mut options = test_options();
        options.paths.models = directory.join("models");
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq2xxs").unwrap();
        let launch = planned_launch_with_hardware(model, &options, None);
        let error = validate_launch(model, &options, &launch).unwrap_err();
        let shard = model
            .directory(&options.paths.models)
            .join(model.shards[0].name.as_str());
        assert!(error.contains("Missing required assets:"));
        assert!(error.contains(&format!("model shard {}", shard.display())));
        assert!(error.contains(&format!("keyhole-control pull {}", model.id)));
        let _ = fs::remove_dir_all(directory);
    }

    #[test]
    fn cold_start_message_names_all_download_commands() {
        let directory = temp_dir("cold-start");
        let mut options = test_options();
        options.paths = Paths {
            data: directory.clone(),
            catalog: directory.join("models.toml"),
            config: directory.join("config.toml"),
            models: directory.join("models"),
            engine: directory.join("bin/keyhole-engine"),
            warm: directory.join("fixtures/nemo-warm-1200.bin"),
            run: directory.join("run"),
        };
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq3s").unwrap();
        let launch = planned_launch_with_hardware(model, &options, None);
        let missing = missing_launch_assets(model, &options, &launch);
        assert!(!missing.model_shards.is_empty());
        assert!(missing.engine);
        assert!(missing.warmup);

        let error = validate_launch(model, &options, &launch).unwrap_err();
        assert!(error.contains(&format!("keyhole-control pull {}", model.id)));
        assert!(error.contains("keyhole-control engine download"));
        assert!(error.contains("keyhole-engine"));
        assert!(error.contains("warm-up fixture"));
        let _ = fs::remove_dir_all(directory);
    }
}
