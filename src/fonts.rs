//! 在后台枚举一次支持中文的系统字体族。字形加载与字重由 GPUI 负责。
use fontique::{Collection, SourceCache};
use std::sync::LazyLock;

/// 判定“可显示中文”的样本字符：常用字 + 中文标点。
const CJK_SAMPLE: [char; 4] = ['中', '文', '图', '，'];

// Clones share the system font index, including localized family names.
static SYSTEM_FONTS: LazyLock<Collection> = LazyLock::new(Collection::default);

pub(crate) fn installed_family(name: &str, installed: &[String]) -> Option<String> {
    if installed.is_empty() {
        return None;
    }
    if installed.iter().any(|family| family == name) {
        return Some(name.to_owned());
    }
    // CoreText may list "PingFang SC" while the picker saved "苹方-简".
    let mut fonts = SYSTEM_FONTS.clone();
    let id = fonts.family_id(name)?;
    installed
        .iter()
        .find(|family| fonts.family_id(family) == Some(id))
        .cloned()
}

static CHINESE_FAMILIES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut collection = SYSTEM_FONTS.clone();
    let mut cache = SourceCache::default();
    let names: Vec<String> = collection
        .family_names()
        .filter(|n| !n.starts_with('.'))
        .map(str::to_string)
        .collect();
    let mut out: Vec<String> = names
        .into_iter()
        .filter(|name| {
            collection.family_by_name(name).is_some_and(|family| {
                family.default_font().is_some_and(|font| {
                    font.load(Some(&mut cache)).is_some_and(|blob| {
                        font.charmap_index()
                            .charmap(blob.as_ref())
                            .is_some_and(|map| {
                                CJK_SAMPLE
                                    .iter()
                                    .all(|c| map.map(*c).is_some_and(|g| g != 0))
                            })
                    })
                })
            })
        })
        .collect();
    out.sort();
    out.dedup();
    out
});

/// 可显示中文的系统字体族（去重、排序，排除以点开头的私有字体）。
pub fn chinese_families() -> Vec<String> {
    CHINESE_FAMILIES.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC-025：本机字体列表含中文字体，且可按名称加载；未知名称返回 None
    #[test]
    fn lists_and_loads_chinese_fonts() {
        let families = chinese_families();
        assert!(!families.is_empty(), "本机应至少有一个可显示中文的字体");
        assert!(families.windows(2).all(|w| w[0] < w[1]), "已排序去重");
        assert!(families.iter().all(|n| !n.starts_with('.')));
        let mut collection = Collection::default();
        let family = collection.family_by_name(&families[0]).unwrap();
        let data = family
            .default_font()
            .unwrap()
            .load(None)
            .expect("列表中的字体应可加载");
        assert!(!data.as_ref().is_empty());
        assert!(collection.family_by_name("不存在的字体XYZ").is_none());
    }
}
