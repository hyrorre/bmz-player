use super::*;

const LOCAL_COURSE_SOURCE: &str = "bmz:local";

#[derive(Default)]
pub(super) struct CourseEditorDataCache {
    pub(super) data: CourseEditorData,
    courses_valid: bool,
    charts_valid: bool,
    loaded_query: Option<String>,
    was_visible: bool,
}

impl CourseEditorDataCache {
    pub(super) fn reload_requirements(&mut self, visible: bool, query: &str) -> (bool, bool) {
        if !visible {
            self.was_visible = false;
            return (false, false);
        }

        let opened = !self.was_visible;
        self.was_visible = true;
        let reload_courses = opened || !self.courses_valid;
        let reload_charts =
            opened || !self.charts_valid || self.loaded_query.as_deref() != Some(query);
        (reload_courses, reload_charts)
    }

    pub(super) fn set_courses(&mut self, courses: Vec<crate::storage::library_db::StoredCourse>) {
        self.data.courses = courses;
        self.courses_valid = true;
    }

    pub(super) fn set_charts(&mut self, query: String, charts: Vec<CourseEditorChart>) {
        self.data.charts = charts;
        self.loaded_query = Some(query);
        self.charts_valid = true;
    }

    pub(super) fn invalidate(&mut self) {
        self.courses_valid = false;
        self.charts_valid = false;
    }
}

impl WinitApp {
    pub(super) fn apply_course_editor_action(&mut self, action: CourseEditorAction) {
        let (result, refresh_select) = match action {
            CourseEditorAction::Save(definition) => {
                (self.save_local_course(&definition).map(CourseEditorResult::Saved), true)
            }
            CourseEditorAction::Delete(course_id) => {
                (self.delete_local_course(course_id).map(CourseEditorResult::Deleted), true)
            }
            CourseEditorAction::Export { path, definition } => (
                self.export_local_course(path, &definition).map(CourseEditorResult::Exported),
                false,
            ),
            CourseEditorAction::Import { path } => {
                (self.import_local_courses(path).map(CourseEditorResult::Imported), true)
            }
        };
        let result = match result {
            Ok(result) => {
                if refresh_select {
                    self.reload_select_items();
                }
                result
            }
            Err(error) => {
                tracing::error!(%error, "course editor action failed");
                CourseEditorResult::Failed(format!("{error:#}"))
            }
        };
        if let Some(egui) = self.ui.egui.as_mut() {
            egui.finish_course_editor_action(result);
        }
    }

    fn course_editor_text(&self) -> Localizer {
        Localizer::new(self.boot.profile_config.ui.locale())
    }

    pub(super) fn save_local_course(
        &mut self,
        definition: &bmz_core::course::CourseDefinition,
    ) -> Result<i64> {
        let mut definition = definition.clone();
        crate::course::normalize_course_definition(&mut definition);
        validate_local_course_definition(&definition, self.course_editor_text())?;
        let position =
            self.boot.library_db.list_courses_by_source(LOCAL_COURSE_SOURCE)?.len() as i64;
        self.boot.library_db.upsert_course(
            LOCAL_COURSE_SOURCE,
            &definition,
            position,
            course_editor_unix_now(),
        )
    }

    /// Deletes a local course and returns its title.
    fn delete_local_course(&mut self, course_id: i64) -> Result<String> {
        let text = self.course_editor_text();
        let course = self
            .boot
            .library_db
            .course_by_id(course_id)?
            .with_context(|| text.text("course-editor-delete-missing"))?;
        if course.source != LOCAL_COURSE_SOURCE {
            anyhow::bail!(text.text("course-editor-delete-imported"));
        }
        self.boot.library_db.delete_course(course_id)?;
        Ok(course.definition.title)
    }

    /// Writes the course as beatoraja course JSON and returns the written path.
    fn export_local_course(
        &self,
        path: PathBuf,
        definition: &bmz_core::course::CourseDefinition,
    ) -> Result<PathBuf> {
        let path = self.course_editor_path(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json =
            crate::course::serialize_beatoraja_course_json(std::slice::from_ref(definition))?;
        std::fs::write(&path, json)
            .with_context(|| format!("write course JSON: {}", path.display()))?;
        Ok(path)
    }

    /// Imports beatoraja course JSON as local courses and returns how many were imported.
    fn import_local_courses(&mut self, path: PathBuf) -> Result<usize> {
        let path = self.course_editor_path(path);
        let json = std::fs::read_to_string(&path)
            .with_context(|| format!("read course JSON: {}", path.display()))?;
        let source_key = path.to_string_lossy().replace('\\', "/");
        let courses = crate::course::parse_beatoraja_course_json(&source_key, &json)?;
        for (position, course) in courses.iter().enumerate() {
            self.boot.library_db.upsert_course(
                LOCAL_COURSE_SOURCE,
                course,
                position as i64,
                course_editor_unix_now(),
            )?;
        }
        Ok(courses.len())
    }

    fn course_editor_path(&self, path: PathBuf) -> PathBuf {
        if path.is_absolute() { path } else { self.boot.profile_paths.root_dir.join(path) }
    }
}

fn validate_local_course_definition(
    definition: &bmz_core::course::CourseDefinition,
    text: Localizer,
) -> Result<()> {
    match crate::course::LocalCourseProblem::of(definition) {
        Some(problem) => anyhow::bail!(problem.message(text)),
        None => Ok(()),
    }
}

fn course_editor_unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn course_definition_with_entries(count: usize) -> bmz_core::course::CourseDefinition {
        bmz_core::course::CourseDefinition {
            key: "local-course-1".to_string(),
            title: "Course".to_string(),
            kind: bmz_core::course::CourseKind::Course,
            entries: vec![
                bmz_core::course::CourseEntry {
                    title_hint: "Chart".to_string(),
                    md5: None,
                    sha256: None,
                    chart_id: Some(1),
                };
                count
            ],
            constraints: bmz_core::course::CourseConstraints::default(),
            trophies: Vec::new(),
            release: false,
        }
    }

    #[test]
    fn local_course_validation_accepts_ten_entries_and_rejects_eleven_in_the_ui_language() {
        let text = Localizer::new(crate::i18n::AppLocale::Ja);
        assert!(
            validate_local_course_definition(&course_definition_with_entries(10), text).is_ok()
        );
        let error = validate_local_course_definition(&course_definition_with_entries(11), text)
            .unwrap_err();
        assert_eq!(error.to_string(), "課題曲は最大10譜面です");
        let english = Localizer::new(crate::i18n::AppLocale::En);
        let error = validate_local_course_definition(&course_definition_with_entries(0), english)
            .unwrap_err();
        assert_eq!(error.to_string(), "Add at least one chart to save the course");
    }

    #[test]
    fn course_editor_cache_reloads_only_when_needed() {
        let mut cache = CourseEditorDataCache::default();

        assert_eq!(cache.reload_requirements(false, ""), (false, false));
        assert_eq!(cache.reload_requirements(true, ""), (true, true));
        cache.set_courses(Vec::new());
        cache.set_charts(String::new(), Vec::new());
        assert_eq!(cache.reload_requirements(true, ""), (false, false));
        assert_eq!(cache.reload_requirements(true, "blue"), (false, true));
        cache.set_charts("blue".to_string(), Vec::new());
        assert_eq!(cache.reload_requirements(true, "blue"), (false, false));

        cache.invalidate();
        assert_eq!(cache.reload_requirements(true, "blue"), (true, true));
    }

    #[test]
    fn course_editor_cache_reloads_after_reopening() {
        let mut cache = CourseEditorDataCache::default();
        assert_eq!(cache.reload_requirements(true, ""), (true, true));
        cache.set_courses(Vec::new());
        cache.set_charts(String::new(), Vec::new());

        assert_eq!(cache.reload_requirements(false, ""), (false, false));
        assert_eq!(cache.reload_requirements(true, ""), (true, true));
    }
}
