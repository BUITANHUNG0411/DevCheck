use super::Store;
use anyhow::{Context, Result};

#[derive(Debug)]
pub struct RunProfileRecord {
    pub name: String,
    pub executable: String,
    pub args: Vec<String>,
    pub directory: String,
}

fn decode(
    (name, executable, arguments, directory): (String, String, String, String),
) -> Result<RunProfileRecord> {
    Ok(RunProfileRecord {
        name,
        executable,
        args: serde_json::from_str(&arguments).context("Invalid saved profile arguments")?,
        directory,
    })
}

impl Store {
    pub async fn run_profiles(&self, project: i64) -> Result<Vec<RunProfileRecord>> {
        sqlx::query_as(
            "SELECT name, executable, arguments, directory FROM run_profiles
             WHERE project_id = ?1 ORDER BY name",
        )
        .bind(project)
        .fetch_all(&self.0)
        .await
        .context("List run profiles")?
        .into_iter()
        .map(decode)
        .collect()
    }

    pub async fn run_profile(&self, project: i64, name: &str) -> Result<Option<RunProfileRecord>> {
        sqlx::query_as(
            "SELECT name, executable, arguments, directory FROM run_profiles
             WHERE project_id = ?1 AND name = ?2",
        )
        .bind(project)
        .bind(name)
        .fetch_optional(&self.0)
        .await
        .context("Read run profile")?
        .map(decode)
        .transpose()
    }

    pub async fn save_run_profile(&self, project: i64, profile: RunProfileRecord) -> Result<()> {
        sqlx::query(
            "INSERT INTO run_profiles (project_id, name, executable, arguments, directory)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(project_id, name) DO UPDATE SET
                executable = excluded.executable, arguments = excluded.arguments,
                directory = excluded.directory",
        )
        .bind(project)
        .bind(profile.name)
        .bind(profile.executable)
        .bind(serde_json::to_string(&profile.args).context("Encode profile arguments")?)
        .bind(profile.directory)
        .execute(&self.0)
        .await
        .context("Save run profile")?;
        Ok(())
    }

    pub async fn delete_run_profile(&self, project: i64, name: &str) -> Result<()> {
        sqlx::query("DELETE FROM run_profiles WHERE project_id = ?1 AND name = ?2")
            .bind(project)
            .bind(name)
            .execute(&self.0)
            .await
            .context("Delete run profile")?;
        Ok(())
    }
}
