use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use directories::ProjectDirs;
use image::DynamicImage;
use rusqlite::{params, Connection};

use crate::ascii_engine::{
    generate_ginkgo_sample, normalize_source_image, rgba_to_png_bytes, AsciiRenderer,
};
use crate::model::{WallpaperRecord, WallpaperSettings};

pub struct AppPaths {
    pub data_dir: PathBuf,
    pub db_path: PathBuf,
    pub daemon_config_path: PathBuf,
    pub daemon_source_path: PathBuf,
    pub daemon_pid_path: PathBuf,
    pub studio_pid_path: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Result<Self, String> {
        let data_dir = if let Some(proj) = ProjectDirs::from("com", "asciiwall", "ASCIIWALL") {
            proj.data_local_dir().to_path_buf()
        } else {
            std::env::current_dir()
                .map_err(|e| format!("Cannot determine data directory: {e}"))?
                .join(".asciiwall-data")
        };

        fs::create_dir_all(&data_dir)
            .map_err(|e| format!("Failed to create app data directory: {e}"))?;

        Ok(Self {
            db_path: data_dir.join("library.db"),
            daemon_config_path: data_dir.join("active_wallpaper.json"),
            daemon_source_path: data_dir.join("active_source.png"),
            daemon_pid_path: data_dir.join("daemon.pid"),
            studio_pid_path: data_dir.join("studio.pid"),
            data_dir,
        })
    }
}

pub struct LibraryDb {
    conn: Connection,
}

impl LibraryDb {
    pub fn open(paths: &AppPaths) -> Result<Self, String> {
        let conn = Connection::open(&paths.db_path)
            .map_err(|e| format!("Failed to open SQLite database: {e}"))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS wallpapers (
                 id            INTEGER PRIMARY KEY AUTOINCREMENT,
                 name          TEXT NOT NULL,
                 favorite      INTEGER NOT NULL DEFAULT 0,
                 created_at    INTEGER NOT NULL,
                 updated_at    INTEGER NOT NULL,
                 settings_json TEXT NOT NULL,
                 source_png    BLOB NOT NULL,
                 thumbnail_png BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS app_meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("Failed to initialize database schema: {e}"))?;

        let db = Self { conn };
        db.seed_default_if_empty()?;
        Ok(db)
    }

    fn seed_default_if_empty(&self) -> Result<(), String> {
        let seeded: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM app_meta WHERE key = 'seeded_v2'",
                [],
                |row| row.get(0),
            )
            .ok();

        if seeded.is_some() {
            return Ok(());
        }

        let sample_img = generate_ginkgo_sample();
        let (norm_img, source_png) = normalize_source_image(sample_img);
        let settings = WallpaperSettings::default_ginkgo_preset();
        let thumb_png = render_thumbnail_png(&norm_img, &settings)?;

        // If an older v1 "Autumn Ginkgo" exists, refresh it with the bright v2 rendering
        let existing_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM wallpapers WHERE name = 'Autumn Ginkgo' ORDER BY id ASC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .ok();

        if let Some(id) = existing_id {
            self.update_wallpaper(id, "Autumn Ginkgo", &settings, &source_png, &thumb_png)?;
        } else {
            let count: i64 = self
                .conn
                .query_row("SELECT COUNT(*) FROM wallpapers", [], |row| row.get(0))
                .unwrap_or(0);
            if count == 0 {
                self.insert_wallpaper("Autumn Ginkgo", &settings, &source_png, &thumb_png)?;
            }
        }

        let _ = self.conn.execute(
            "INSERT OR REPLACE INTO app_meta (key, value) VALUES ('seeded_v2', '1')",
            [],
        );
        Ok(())
    }

    pub fn list_wallpapers(&self) -> Result<Vec<WallpaperRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, name, favorite, created_at, updated_at, settings_json, thumbnail_png
                 FROM wallpapers
                 ORDER BY favorite DESC, updated_at DESC, id DESC",
            )
            .map_err(|e| format!("Failed to query wallpapers: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let settings_json: String = row.get(5)?;
                let settings: WallpaperSettings =
                    serde_json::from_str(&settings_json).unwrap_or_default();
                Ok(WallpaperRecord {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    favorite: row.get::<_, i64>(2)? != 0,
                    created_at: row.get(3)?,
                    updated_at: row.get(4)?,
                    settings,
                    thumbnail_png: row.get(6)?,
                })
            })
            .map_err(|e| format!("Failed to read wallpaper rows: {e}"))?;

        let mut list = Vec::new();
        for item in rows {
            if let Ok(rec) = item {
                list.push(rec);
            }
        }
        Ok(list)
    }

    pub fn load_source_image(&self, id: i64) -> Result<(DynamicImage, Vec<u8>), String> {
        let bytes: Vec<u8> = self
            .conn
            .query_row(
                "SELECT source_png FROM wallpapers WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(|e| format!("Failed to load wallpaper source image: {e}"))?;

        let img = image::load_from_memory(&bytes)
            .map_err(|e| format!("Stored source image is corrupted: {e}"))?;
        Ok((img, bytes))
    }

    pub fn insert_wallpaper(
        &self,
        name: &str,
        settings: &WallpaperSettings,
        source_png: &[u8],
        thumbnail_png: &[u8],
    ) -> Result<i64, String> {
        let now = unix_now();
        let settings_json =
            serde_json::to_string(settings).map_err(|e| format!("Serialize error: {e}"))?;
        self.conn
            .execute(
                "INSERT INTO wallpapers (name, favorite, created_at, updated_at, settings_json, source_png, thumbnail_png)
                 VALUES (?1, 0, ?2, ?2, ?3, ?4, ?5)",
                params![name.trim(), now, settings_json, source_png, thumbnail_png],
            )
            .map_err(|e| format!("Failed to save wallpaper: {e}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn update_wallpaper(
        &self,
        id: i64,
        name: &str,
        settings: &WallpaperSettings,
        source_png: &[u8],
        thumbnail_png: &[u8],
    ) -> Result<(), String> {
        let now = unix_now();
        let settings_json =
            serde_json::to_string(settings).map_err(|e| format!("Serialize error: {e}"))?;
        self.conn
            .execute(
                "UPDATE wallpapers
                 SET name = ?1, updated_at = ?2, settings_json = ?3, source_png = ?4, thumbnail_png = ?5
                 WHERE id = ?6",
                params![name.trim(), now, settings_json, source_png, thumbnail_png, id],
            )
            .map_err(|e| format!("Failed to update wallpaper: {e}"))?;
        Ok(())
    }

    pub fn toggle_favorite(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE wallpapers SET favorite = CASE WHEN favorite = 0 THEN 1 ELSE 0 END WHERE id = ?1",
                params![id],
            )
            .map_err(|e| format!("Failed to update favorite: {e}"))?;
        Ok(())
    }

    pub fn delete_wallpaper(&self, id: i64) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM wallpapers WHERE id = ?1", params![id])
            .map_err(|e| format!("Failed to delete wallpaper: {e}"))?;
        Ok(())
    }
}

pub fn render_thumbnail_png(
    img: &DynamicImage,
    settings: &WallpaperSettings,
) -> Result<Vec<u8>, String> {
    let mut renderer = AsciiRenderer::new();
    let mut box_scratch = Vec::new();
    let mut canvas = Vec::new();
    let w = 440u32;
    let h = 248u32;
    renderer.render_canvas_rgba(img, settings, w, h, 0.12, &mut box_scratch, &mut canvas);
    rgba_to_png_bytes(&canvas, w, h)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_library_seed_and_crud() {
        let dir = std::env::temp_dir().join(format!("ascii_wall_db_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = AppPaths {
            db_path: dir.join("library.db"),
            daemon_config_path: dir.join("active.json"),
            daemon_source_path: dir.join("active.png"),
            daemon_pid_path: dir.join("daemon.pid"),
            studio_pid_path: dir.join("studio.pid"),
            data_dir: dir.clone(),
        };

        let db = LibraryDb::open(&paths).unwrap();
        let initial = db.list_wallpapers().unwrap();
        assert_eq!(initial.len(), 1);
        assert_eq!(initial[0].name, "Autumn Ginkgo");

        let (img, png) = db.load_source_image(initial[0].id).unwrap();
        assert!(img.width() > 0 && !png.is_empty());

        let mut custom = WallpaperSettings::default();
        custom.box_scale = 0.5;
        let thumb = render_thumbnail_png(&img, &custom).unwrap();
        let new_id = db.insert_wallpaper("Centered Box", &custom, &png, &thumb).unwrap();
        db.toggle_favorite(new_id).unwrap();

        let all = db.list_wallpapers().unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, new_id);
        assert!(all[0].favorite);

        db.delete_wallpaper(new_id).unwrap();
        assert_eq!(db.list_wallpapers().unwrap().len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
