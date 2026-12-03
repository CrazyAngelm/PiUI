//! Native installations for transferred provider sessions.
use super::*;
use crate::acp::{AcpLaunch, builtin_acp_descriptors, probe_acp_version, resolve_acp_command};
use crate::git::runner::run_contained;
use piui_contracts::native_work::{HistoryFormat, Producer};

pub fn native_work_harness(format: HistoryFormat) -> Result<HarnessKind, NativeRuntimeError> {
    match format {
        HistoryFormat::ClaudeTranscriptV1 => Ok(HarnessKind::ClaudeCode),
        HistoryFormat::CodexRolloutV1 => Ok(HarnessKind::Codex),
        HistoryFormat::AntigravityConversationV1 => AcpAgentId::new("antigravity")
            .map(HarnessKind::Acp)
            .map_err(|_| NativeRuntimeError::InvalidConfiguration),
    }
}

pub async fn codex_work_installation(
    cwd: &Path,
    profile: Option<&Path>,
) -> Result<Producer, NativeRuntimeError> {
    settle_search_path().await?;
    let install = resolve_harness_launch(HarnessKind::Codex)?;
    let format = HistoryFormat::CodexRolloutV1;
    let version = install
        .version
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    if !format.supports_version(&version) {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    let mut environment =
        native_sign_in_environment(HarnessKind::Codex, crate::search_path::host_environment());
    if let Some(profile) = profile {
        configure_codex_profile(&mut environment, profile);
    }
    let args = install
        .args
        .into_iter()
        .chain(["login".into(), "status".into()]);
    let output = run_contained(
        &install.program,
        crate::git::GitRequest {
            cwd,
            args: args.map(Into::into).collect(),
            stdin: &[],
            stdout_limit: crate::git::STATUS_OUTPUT_LIMIT,
            timeout: REQUEST_TIMEOUT,
            access: crate::git::GitAccess::Read,
        },
        &environment,
    )
    .await
    .map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
    let logged_in = |message: &str| {
        message.lines().any(|line| {
            matches!(
                line.trim(),
                "Logged in using ChatGPT" | "Logged in using API key"
            )
        })
    };
    if !output.success()
        || !(logged_in(&String::from_utf8_lossy(&output.stdout)) || logged_in(&output.stderr))
    {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    Ok(Producer {
        format,
        version,
        rollout_file_name: None,
    })
}

pub fn codex_work_home() -> Result<PathBuf, NativeRuntimeError> {
    let root = match std::env::var_os("CODEX_HOME").filter(|value| !value.is_empty()) {
        Some(value) => PathBuf::from(value),
        None => native_home_dir()?.join(".codex"),
    };
    if !root.is_absolute() {
        return Err(NativeRuntimeError::InvalidConfiguration);
    }
    std::fs::canonicalize(root).map_err(|_| NativeRuntimeError::InvalidConfiguration)
}

fn configure_codex_profile(environment: &mut Vec<(OsString, OsString)>, profile: &Path) {
    environment.retain(|(name, _)| {
        ![
            "CODEX_HOME",
            "CODEX_SQLITE_HOME",
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
        ]
        .iter()
        .any(|key| name.to_string_lossy().eq_ignore_ascii_case(key))
    });
    for name in ["CODEX_HOME", "CODEX_SQLITE_HOME"] {
        environment.push((name.into(), process_directory(profile).into_os_string()));
    }
}

pub fn resolve_work_vendor_login(
    provider: HistoryFormat,
    profile: &Path,
) -> Result<(NativeSignInLaunch, Vec<(OsString, OsString)>), NativeRuntimeError> {
    crate::search_path::settle();
    match provider {
        HistoryFormat::CodexRolloutV1 => {
            let mut launch = resolve_native_sign_in(HarnessKind::Codex)?;
            if launch.args.last().map(String::as_str) != Some("login") {
                launch.args.push("login".into());
            }
            let mut environment = native_sign_in_environment(
                HarnessKind::Codex,
                crate::search_path::host_environment(),
            );
            configure_codex_profile(&mut environment, profile);
            Ok((launch, environment))
        }
        HistoryFormat::AntigravityConversationV1 => {
            let (mut launch, _) = work_antigravity_command(profile)?;
            launch.command.args.push("--login".into());
            let environment =
                crate::acp::acp_environment(&crate::search_path::host_environment(), &[]);
            Ok((
                NativeSignInLaunch {
                    program: launch.command.program,
                    args: launch.command.args,
                },
                environment,
            ))
        }
        HistoryFormat::ClaudeTranscriptV1 => Err(NativeRuntimeError::InvalidConfiguration),
    }
}

pub fn antigravity_work_home() -> Result<PathBuf, NativeRuntimeError> {
    let home = native_home_dir()?;
    canonical_gemini_home(&home)
}

fn canonical_gemini_home(home: &Path) -> Result<PathBuf, NativeRuntimeError> {
    let gemini = home.join(".gemini");
    match std::fs::canonicalize(&gemini) {
        Ok(path) => Ok(path),
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && std::fs::symlink_metadata(&gemini)
                    .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound) =>
        {
            std::fs::canonicalize(home)
                .map(|path| path.join(".gemini"))
                .map_err(|_| NativeRuntimeError::InvalidConfiguration)
        }
        Err(_) => Err(NativeRuntimeError::InvalidConfiguration),
    }
}

#[cfg(all(test, unix))]
#[test]
fn relative_antigravity_profile_uses_the_real_home_depth() {
    let root = tempfile::tempdir().unwrap();
    let actual = root.path().join("volume").join("accounts").join("home");
    std::fs::create_dir_all(&actual).unwrap();
    let alias = root.path().join("short");
    std::os::unix::fs::symlink(&actual, &alias).unwrap();
    let profile = actual.join("host").join("native-profile");
    std::fs::create_dir_all(&profile).unwrap();
    let profile = std::fs::canonicalize(profile).unwrap();
    let gemini = canonical_gemini_home(&alias).unwrap();
    assert_eq!(gemini, actual.canonicalize().unwrap().join(".gemini"));
    std::fs::create_dir(&gemini).unwrap();
    assert_eq!(canonical_gemini_home(&alias).unwrap(), gemini);
    let relative = relative_profile(&gemini, &profile).unwrap();
    assert_eq!(gemini.join(relative).canonicalize().unwrap(), profile);
}

fn relative_profile(home: &Path, profile: &Path) -> Result<String, NativeRuntimeError> {
    let home = process_directory(home);
    let profile = process_directory(profile);
    let shared = home
        .ancestors()
        .find(|ancestor| ancestor.is_absolute() && profile.starts_with(ancestor))
        .ok_or(NativeRuntimeError::InvalidConfiguration)?;
    let up = home
        .strip_prefix(shared)
        .map_err(|_| NativeRuntimeError::InvalidConfiguration)?;
    let down = profile
        .strip_prefix(shared)
        .map_err(|_| NativeRuntimeError::InvalidConfiguration)?;
    let proposed: PathBuf = std::iter::repeat_n("..", up.components().count()).collect();
    proposed
        .join(down)
        .to_str()
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or(NativeRuntimeError::InvalidConfiguration)
}

/// Uses the shipped executable. Antigravity interprets the profile flag
/// relative to its Gemini home directory on the same host volume.
pub fn work_antigravity_command(
    profile: &Path,
) -> Result<(AcpLaunch, Producer), NativeRuntimeError> {
    let descriptor = builtin_acp_descriptors()
        .into_iter()
        .find(|descriptor| descriptor.id.as_str() == "antigravity")
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    let mut command = resolve_acp_command(&descriptor.command)
        .map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
    let version = probe_acp_version(&descriptor, &command, false)
        .version
        .ok_or(NativeRuntimeError::HarnessUnavailable)?;
    let format = HistoryFormat::AntigravityConversationV1;
    if !format.supports_version(&version) {
        return Err(NativeRuntimeError::HarnessUnavailable);
    }
    command.args.extend([
        "--disable-telemetry".into(),
        "--include-default-customizations=false".into(),
        "--app-data-dir".into(),
        relative_profile(&antigravity_work_home()?, profile)?,
    ]);
    Ok((
        AcpLaunch {
            agent: descriptor.id,
            display_name: descriptor.display_name,
            command,
            environment: Vec::new(),
            capabilities: descriptor.capabilities,
            nano: None,
        },
        Producer {
            format,
            version,
            rollout_file_name: None,
        },
    ))
}

pub async fn antigravity_work_installation(profile: &Path) -> Result<Producer, NativeRuntimeError> {
    settle_search_path().await?;
    let (install, producer) = work_antigravity_command(profile)?;
    let node = resolve_node()?;
    // A signed-in server replies missing (-32002) for the fresh UUID. A
    // signed-out one refuses the lookup (-32000). Neither runs a turn.
    let mut args: Vec<OsString> = vec![
        "--input-type=module".into(),
        "-".into(),
        process_directory(&install.command.program).into_os_string(),
        uuid::Uuid::new_v4().to_string().into(),
    ];
    args.extend(install.command.args.into_iter().map(Into::into));
    let environment = crate::acp::acp_environment(&crate::search_path::host_environment(), &[]);
    let result = run_contained(
        &node,
        crate::git::GitRequest {
            cwd: profile,
            args,
            stdin: include_bytes!("../bridge/agy-work-auth.mjs"),
            stdout_limit: crate::git::STATUS_OUTPUT_LIMIT,
            timeout: REQUEST_TIMEOUT,
            access: crate::git::GitAccess::Read,
        },
        &environment,
    )
    .await
    .map_err(|_| NativeRuntimeError::HarnessUnavailable)?;
    result
        .success()
        .then_some(producer)
        .ok_or(NativeRuntimeError::HarnessUnavailable)
}
