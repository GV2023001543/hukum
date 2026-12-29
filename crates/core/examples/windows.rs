//! Prints open windows as: id, program, class, administrator, title length.
//! Titles are left out because they can be private.
fn main() {
    hukum_core::window::use_real_pixels();
    for id in hukum_core::window::list() {
        if let Ok(w) = hukum_core::window::describe(id) {
            println!(
                "{id} {} {} admin={} title={}",
                w.exe,
                w.class_name,
                w.elevated,
                w.title.len()
            );
        }
    }
    if let Ok(apps) = hukum_core::apps::list() {
        let blocked: Vec<_> = apps
            .iter()
            .filter(|a| a.is_blocked())
            .map(|a| &a.name)
            .collect();
        println!("{} apps, blocked: {blocked:?}", apps.len());
    }
}
