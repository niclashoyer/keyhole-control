use crate::catalog::{Catalog, Model};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub data: PathBuf,
    pub catalog: PathBuf,
    pub models: PathBuf,
    pub engine: PathBuf,
    pub warm: PathBuf,
    pub run: PathBuf,
}

impl Paths {
    pub fn resolve() -> Result<Self, String> {
        let root = env_path(&["KEYPIN_ROOT", "KEYHOLE_ROOT"]);
        let data = if let Some(path) = env_path(&["KEYPIN_DATA"]) {
            path
        } else if let Some(path) = env_path(&["XDG_DATA_HOME"]) {
            path.join("keypin")
        } else {
            let home = env_path(&["HOME"])
                .ok_or_else(|| "HOME is not set; set KEYPIN_DATA or XDG_DATA_HOME".to_string())?;
            home.join(".local/share/keypin")
        };
        let models = env_path(&["KEYPIN_MODELS", "KEYHOLE_MODELS"]).unwrap_or_else(|| {
            root.as_ref()
                .map(|path| path.join("models"))
                .unwrap_or_else(|| data.join("models"))
        });
        let engine = env_path(&["KEYPIN_ENGINE", "KEYHOLE_ENGINE"]).unwrap_or_else(|| {
            root.as_ref()
                .map(|path| path.join("engine/target/release/keyhole-engine"))
                .unwrap_or_else(|| data.join("bin/keyhole-engine"))
        });
        let warm = env_path(&["KEYPIN_WARM", "KEYHOLE_WARM"]).unwrap_or_else(|| {
            root.as_ref()
                .map(|path| path.join("engine/fixtures/nemo-warm-1200.bin"))
                .unwrap_or_else(|| data.join("fixtures/nemo-warm-1200.bin"))
        });
        let catalog = env_path(&["KEYPIN_MODELS_TOML"]).unwrap_or_else(|| data.join("models.toml"));
        Ok(Self {
            run: data.join("run"),
            data,
            catalog,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchOptions {
    pub paths: Paths,
    pub context: u64,
    pub ram_gb: String,
    pub port: u16,
    pub head: bool,
    pub vision: bool,
    pub spare_gb: String,
    pub sampling: String,
    pub park: String,
}

impl LaunchOptions {
    fn from_env(paths: Paths) -> Self {
        let context = env::var("KEYHOLE_CTX")
            .ok()
            .and_then(|value| parse_context(&value).ok())
            .unwrap_or(32_768);
        let ram_gb = env::var("KEYHOLE_RAM_GB").unwrap_or_else(|_| "24".to_string());
        let port = env::var("KEYHOLE_PORT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(8080);
        let head = env::var("KEYHOLE_HEAD")
            .map(|value| value != "0")
            .unwrap_or(true);
        let vision = env::var("KEYHOLE_VISION")
            .map(|value| value != "0")
            .unwrap_or(true);
        let spare_gb = env::var("KEYHOLE_SPARE_GB").unwrap_or_else(|_| "0.6".to_string());
        let sampling = env::var("KEYHOLE_SAMPLING").unwrap_or_else(|_| "model".to_string());
        let park = env::var("KEYHOLE_PARK").unwrap_or_else(|_| "2".to_string());
        Self {
            paths,
            context,
            ram_gb,
            port,
            head,
            vision,
            spare_gb,
            sampling,
            park,
        }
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

pub fn planned_launch(model: &Model, options: &LaunchOptions) -> Launch {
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
        options.ram_gb.clone(),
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
    Launch {
        program: options.paths.engine.clone(),
        args,
        env: environment,
        stop_dir: options.paths.run.clone(),
        model_path,
        warm_path,
    }
}

pub fn validate_launch(
    model: &Model,
    options: &LaunchOptions,
    launch: &Launch,
) -> Result<(), String> {
    for shard in &model.shards {
        let path = model
            .directory(&options.paths.models)
            .join(shard.name.as_str());
        if !path.is_file() {
            return Err(format!(
                "model shard {} is missing; model downloads are not implemented yet",
                path.display()
            ));
        }
    }
    if !launch.warm_path.is_file() {
        return Err(format!(
            "warm-up fixture {} is missing; provide KEYPIN_WARM or place it in the keypin data directory",
            launch.warm_path.display()
        ));
    }
    if launch.program.components().count() > 1 && !launch.program.is_file() {
        return Err(format!(
            "keyhole-engine {} is missing; set KEYPIN_ENGINE to an engine executable",
            launch.program.display()
        ));
    }
    Ok(())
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
        .ok_or_else(|| "a model id is required; use 'keypin list'".to_string())?;
    let mut context = None;
    let mut ram_gb = None;
    let mut port = None;
    let mut head = None;
    let mut vision = None;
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
            "--head" => head = Some(true),
            "--no-head" => head = Some(false),
            "--vision" => vision = Some(true),
            "--no-vision" => vision = Some(false),
            "--spare-gb" => spare_gb = Some(take_value(args, &mut index)?),
            "--sampling" => sampling = Some(take_value(args, &mut index)?),
            "--park" => park = Some(take_value(args, &mut index)?),
            option => return Err(format!("unknown option '{option}'")),
        }
        index += 1;
    }
    let mut options = LaunchOptions::from_env(Paths::resolve()?);
    if let Some(value) = context {
        options.context = value;
    }
    if let Some(value) = ram_gb {
        options.ram_gb = value;
    }
    if let Some(value) = port {
        options.port = value;
    }
    if let Some(value) = head {
        options.head = value;
    }
    if let Some(value) = vision {
        options.vision = value;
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
    Ok((model_id.clone(), options))
}

pub fn print_list(catalog: &Catalog) {
    for model in catalog.models() {
        println!("{} ({} bytes)", model.id, model.total_size());
        for shard in &model.shards {
            println!("  {} {}", shard.name, model.download_url(shard));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_accepts_k_suffix() {
        assert_eq!(parse_context("128k").unwrap(), 131_072);
        assert_eq!(parse_context("32768").unwrap(), 32_768);
        assert!(parse_context("0").is_err());
    }

    #[test]
    fn launch_uses_nemo_defaults() {
        let paths = Paths {
            data: PathBuf::from("/tmp/keypin-test"),
            catalog: PathBuf::from("/tmp/keypin-test/models.toml"),
            models: PathBuf::from("/tmp/keypin-test/models"),
            engine: PathBuf::from("/tmp/keypin-test/bin/keyhole-engine"),
            warm: PathBuf::from("/tmp/keypin-test/fixtures/nemo-warm-1200.bin"),
            run: PathBuf::from("/tmp/keypin-test/run"),
        };
        let options = LaunchOptions::from_env(paths);
        let catalog = Catalog::bundled().unwrap();
        let model = catalog.find_model("nemochonk-gsq-iq2xxs").unwrap();
        let launch = planned_launch(model, &options);
        assert_eq!(launch.args.first(), Some(&"serve".to_string()));
        assert!(launch.args.contains(&"--ctx".to_string()));
        assert!(launch.args.contains(&"32768".to_string()));
        assert!(launch.args.contains(&"--ram-gb".to_string()));
        assert!(launch.args.contains(&"24".to_string()));
        assert_eq!(launch.env.get("KEYHOLE_PARK"), Some(&"2".to_string()));
        assert_eq!(launch.env.get("KEYHOLE_SPARE_GB"), Some(&"0.6".to_string()));
    }
}
