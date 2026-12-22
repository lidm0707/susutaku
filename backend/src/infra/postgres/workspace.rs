//! Postgres adapter for the `workspaces` + `projects` tables.

use async_trait::async_trait;
use task_rs::{ProjectRow, RepoUrl, StoreError, WorkspaceRow};

use super::{PgTask, Store};
use crate::domain::{NewProject, NewWorkspace};
use crate::port::outbound::{ProjectRepo, WorkspaceRepo};

impl Store {
    /// Seed one workspace + one project on first boot; no-op once any
    /// workspace exists (both are renameable via the API).
    pub async fn ensure_default_board(&self) -> Result<(), StoreError> {
        use task_rs::{DEFAULT_PROJECT_NAME, DEFAULT_WORKSPACE_NAME};
        if !self.list_workspaces().await?.is_empty() {
            return Ok(());
        }
        let ws = self.create_workspace(DEFAULT_WORKSPACE_NAME).await?;
        self.create_project(ws.id, DEFAULT_PROJECT_NAME).await?;
        Ok(())
    }

    pub async fn create_workspace(&self, name: &str) -> Result<WorkspaceRow, StoreError> {
        let row = sqlx::query_as!(
            WorkspaceRow,
            r#"INSERT INTO workspaces (name) VALUES ($1)
               RETURNING id, name"#,
            name,
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(d) if d.code().as_deref() == Some("23505") => StoreError::WorkspaceTaken,
            _ => StoreError::Db(e),
        })?;
        Ok(row)
    }

    pub async fn list_workspaces(&self) -> Result<Vec<WorkspaceRow>, StoreError> {
        let rows = sqlx::query_as!(
            WorkspaceRow,
            r#"SELECT id, name FROM workspaces ORDER BY id"#
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn delete_workspace(&self, id: i64) -> Result<(), StoreError> {
        let res = sqlx::query!(r#"DELETE FROM workspaces WHERE id = $1"#, id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NoSuchWorkspace);
        }
        Ok(())
    }

    pub async fn create_project(
        &self,
        workspace_id: i64,
        name: &str,
    ) -> Result<ProjectRow, StoreError> {
        let row = sqlx::query_as!(
            ProjectRow,
            r#"INSERT INTO projects (workspace_id, name) VALUES ($1, $2)
               RETURNING id, workspace_id, name, repo_url"#,
            workspace_id,
            name,
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|e| match e.as_database_error() {
            Some(d) if d.code().as_deref() == Some("23505") => StoreError::ProjectTaken,
            _ => StoreError::Db(e),
        })?;
        Ok(row)
    }

    pub async fn list_projects(&self, workspace_id: i64) -> Result<Vec<ProjectRow>, StoreError> {
        let rows = sqlx::query_as!(
            ProjectRow,
            r#"SELECT id, workspace_id, name, repo_url FROM projects
               WHERE workspace_id = $1 ORDER BY id"#,
            workspace_id
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Bind (or with `None` unbind) the project's git repository.
    pub async fn set_project_repo(
        &self,
        id: i64,
        repo_url: Option<&str>,
    ) -> Result<ProjectRow, StoreError> {
        sqlx::query_as!(
            ProjectRow,
            r#"UPDATE projects SET repo_url = $2 WHERE id = $1
               RETURNING id, workspace_id, name, repo_url"#,
            id,
            repo_url,
        )
        .fetch_optional(&self.pool)
        .await?
        .ok_or(StoreError::NoSuchProject)
    }

    pub async fn project_repo(&self, id: i64) -> Result<Option<String>, StoreError> {
        let repo = sqlx::query_scalar!(r#"SELECT repo_url FROM projects WHERE id = $1"#, id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(repo.flatten())
    }

    pub async fn delete_project(&self, id: i64) -> Result<(), StoreError> {
        let res = sqlx::query!(r#"DELETE FROM projects WHERE id = $1"#, id)
            .execute(&self.pool)
            .await?;
        if res.rows_affected() == 0 {
            return Err(StoreError::NoSuchProject);
        }
        Ok(())
    }
}

#[async_trait]
impl WorkspaceRepo for PgTask {
    async fn list(&self) -> Result<Vec<WorkspaceRow>, StoreError> {
        self.store().list_workspaces().await
    }

    async fn create(&self, ws: NewWorkspace) -> Result<WorkspaceRow, StoreError> {
        self.store().create_workspace(&ws.name).await
    }

    async fn remove(&self, id: i64) -> Result<(), StoreError> {
        self.store().delete_workspace(id).await
    }
}

#[async_trait]
impl ProjectRepo for PgTask {
    async fn list(&self, workspace_id: i64) -> Result<Vec<ProjectRow>, StoreError> {
        self.store().list_projects(workspace_id).await
    }

    async fn create(&self, p: NewProject) -> Result<ProjectRow, StoreError> {
        self.store().create_project(p.workspace_id, &p.name).await
    }

    async fn set_repo(&self, id: i64, repo: Option<RepoUrl>) -> Result<ProjectRow, StoreError> {
        self.store()
            .set_project_repo(id, repo.as_ref().map(RepoUrl::as_str))
            .await
    }

    async fn repo(&self, id: i64) -> Result<Option<RepoUrl>, StoreError> {
        // only validated URLs are stored; anything else counts as unbound
        Ok(self
            .store()
            .project_repo(id)
            .await?
            .and_then(|u| RepoUrl::parse(&u).ok()))
    }

    async fn remove(&self, id: i64) -> Result<(), StoreError> {
        self.store().delete_project(id).await
    }
}
