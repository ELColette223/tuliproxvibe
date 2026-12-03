use log::debug;
use path_clean::PathClean;
use std::path::PathBuf;
use tokio::{fs, io::AsyncWriteExt};
use tuliprox_core::model::MetadataUpdateConfig;

/// Resolve the configured metadata cache path relative to the application storage directory.
pub fn resolve_metadata_storage_path(
    metadata_update_config: Option<&MetadataUpdateConfig>,
    storage_dir: &str,
) -> PathBuf {
    let configured_path = metadata_update_config.map_or_else(
        || PathBuf::from(shared::defaults::default_metadata_path()),
        |c| {
            if c.cache_path.is_empty() {
                PathBuf::from(shared::defaults::default_metadata_path())
            } else {
                PathBuf::from(c.cache_path.clone())
            }
        },
    );
    if configured_path.is_absolute() {
        configured_path.clean()
    } else {
        PathBuf::from(storage_dir).join(configured_path).clean()
    }
}

/// On-disk cache for raw TMDB movie and series documents.
#[derive(Debug, Clone)]
pub struct MetadataStorage {
    storage_dir: PathBuf,
}

impl MetadataStorage {
    pub fn new(storage_dir: PathBuf) -> Self { Self { storage_dir } }

    fn get_tmdb_movie_data_file_path(&self, tmdb_id: u32) -> PathBuf {
        self.storage_dir.join("movie").join(format!("movie_{tmdb_id}.tmdb"))
    }

    fn get_tmdb_series_data_file_path(&self, tmdb_id: u32) -> PathBuf {
        self.storage_dir.join("series").join(format!("series_{tmdb_id}.tmdb"))
    }

    // write raw tmdb movie info
    pub async fn store_tmdb_movie_info(&self, movie_id: u32, content: &[u8]) -> std::io::Result<PathBuf> {
        let file_path = self.get_tmdb_movie_data_file_path(movie_id);
        debug!("Storing raw tmdb movie metadata for {}", file_path.clean().display());
        self.store_file(content, file_path).await
    }

    pub async fn read_tmdb_movie_info(&self, movie_id: u32) -> std::io::Result<Vec<u8>> {
        fs::read(self.get_tmdb_movie_data_file_path(movie_id)).await
    }

    // write raw tmdb series info
    pub async fn store_tmdb_series_info(&self, series_id: u32, content: &[u8]) -> std::io::Result<PathBuf> {
        let file_path = self.get_tmdb_series_data_file_path(series_id);
        debug!("Storing raw tmdb series metadata for {}", file_path.clean().display());
        self.store_file(content, file_path).await
    }

    pub async fn read_tmdb_series_info(&self, series_id: u32) -> std::io::Result<Vec<u8>> {
        fs::read(self.get_tmdb_series_data_file_path(series_id)).await
    }

    async fn store_file(&self, content: &[u8], file_path: PathBuf) -> std::io::Result<PathBuf> {
        // Ensure parent directory exists - unconditionally
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).await?;
        }

        let mut file = fs::File::create(&file_path).await?;
        file.write_all(content).await?;
        file.flush().await?;
        Ok(file_path)
    }
}

#[cfg(test)]
mod tests {
    use super::MetadataStorage;

    #[tokio::test]
    async fn tmdb_movie_and_series_cache_entries_do_not_collide() {
        let dir = tempfile::tempdir().unwrap();
        let storage = MetadataStorage::new(dir.path().to_path_buf());
        let movie = br#"{"title":"Movie"}"#;
        let series = br#"{"name":"Series"}"#;
        storage.store_tmdb_movie_info(42, movie).await.unwrap();
        storage.store_tmdb_series_info(42, series).await.unwrap();
        assert_eq!(storage.read_tmdb_movie_info(42).await.unwrap(), movie);
        assert_eq!(storage.read_tmdb_series_info(42).await.unwrap(), series);
    }
}
