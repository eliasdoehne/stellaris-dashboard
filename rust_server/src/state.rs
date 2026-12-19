use crate::colors::ColorCache;
use crate::config::AppConfig;
use crate::db::DbPool;
use crate::game_index::GameIndex;
use crate::loc::Localizer;
use crate::routes::galaxy::GalaxyCache;
use crate::routes::graphs::GraphCache;
use crate::routes::search::SearchCache;
use minijinja::Environment;
use std::sync::Arc;

pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db_pool: Arc<DbPool>,
    pub loc: Arc<Localizer>,
    pub game_index: Arc<GameIndex>,
    pub colors: ColorCache,
    pub galaxy_cache: GalaxyCache,
    pub graph_cache: GraphCache,
    pub search_cache: SearchCache,
    pub templates: Environment<'static>,
}

impl AppState {
    pub fn new(config: AppConfig) -> Self {
        let loc_files = config.localization_files();
        let data_dirs = config.game_data_dirs();
        let loc = Arc::new(Localizer::load(&loc_files, &data_dirs));
        let db_pool = Arc::new(DbPool::new(config.db_path()));
        let game_index = Arc::new(GameIndex::new(
            config.db_path(),
            Arc::clone(&db_pool),
            Arc::clone(&loc),
        ));
        let templates = crate::templates::build_env(&config.templates_dir);
        Self {
            config: Arc::new(config),
            db_pool,
            loc,
            game_index,
            colors: ColorCache::default(),
            galaxy_cache: GalaxyCache::new(8),
            graph_cache: GraphCache::new(24),
            search_cache: SearchCache::default(),
            templates,
        }
    }

    pub fn render_template(
        &self,
        name: &str,
        ctx: minijinja::Value,
    ) -> Result<String, String> {
        let tmpl = self
            .templates
            .get_template(name)
            .map_err(|e| format!("template lookup error ({}): {}", name, e))?;
        tmpl.render(ctx)
            .map_err(|e| format!("template render error ({}): {}", name, e))
    }
}
