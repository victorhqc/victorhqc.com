use gpui_kit::component::Icon;

pub(crate) enum DesktopIcon {
    Archive,
    ArrowLeft,
    Bug,
    Copy,
    House,
    ImageUp,
    PanelLeftClose,
    PanelLeftOpen,
    Pencil,
    Plus,
    LoaderPinwheel,
    RotateCw,
    Rows,
    LayoutGrid,
    Save,
    Search,
    Trash,
}

impl DesktopIcon {
    fn svg(&self) -> &'static [u8] {
        match self {
            DesktopIcon::Archive => include_bytes!("../../assets/icons/archive.svg"),
            DesktopIcon::ArrowLeft => include_bytes!("../../assets/icons/arrow-left.svg"),
            DesktopIcon::Bug => include_bytes!("../../assets/icons/bug.svg"),
            DesktopIcon::Copy => include_bytes!("../../assets/icons/copy.svg"),
            DesktopIcon::House => include_bytes!("../../assets/icons/house.svg"),
            DesktopIcon::ImageUp => include_bytes!("../../assets/icons/image-up.svg"),
            DesktopIcon::PanelLeftClose => {
                include_bytes!("../../assets/icons/panel-left-close.svg")
            }
            DesktopIcon::PanelLeftOpen => include_bytes!("../../assets/icons/panel-left-open.svg"),
            DesktopIcon::Pencil => include_bytes!("../../assets/icons/pencil.svg"),
            DesktopIcon::Plus => include_bytes!("../../assets/icons/plus.svg"),
            DesktopIcon::LoaderPinwheel => include_bytes!("../../assets/icons/loader-pinwheel.svg"),
            DesktopIcon::RotateCw => include_bytes!("../../assets/icons/rotate-cw.svg"),
            DesktopIcon::Rows => include_bytes!("../../assets/icons/rows-3.svg"),
            DesktopIcon::LayoutGrid => include_bytes!("../../assets/icons/layout-grid.svg"),
            DesktopIcon::Save => include_bytes!("../../assets/icons/save.svg"),
            DesktopIcon::Search => include_bytes!("../../assets/icons/search.svg"),
            DesktopIcon::Trash => include_bytes!("../../assets/icons/trash.svg"),
        }
    }
}

impl From<DesktopIcon> for Icon {
    fn from(icon: DesktopIcon) -> Self {
        Icon::default().data(icon.svg())
    }
}

#[cfg(test)]
mod tests {
    use super::DesktopIcon;
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn supplied_icons_rasterize_as_distinct_visible_shapes(cx: &mut TestAppContext) {
        let renderer = cx.update(|cx| cx.svg_renderer());
        let icons = [
            DesktopIcon::Archive,
            DesktopIcon::ArrowLeft,
            DesktopIcon::Bug,
            DesktopIcon::Copy,
            DesktopIcon::House,
            DesktopIcon::ImageUp,
            DesktopIcon::PanelLeftClose,
            DesktopIcon::PanelLeftOpen,
            DesktopIcon::Pencil,
            DesktopIcon::Plus,
            DesktopIcon::LoaderPinwheel,
            DesktopIcon::RotateCw,
            DesktopIcon::Rows,
            DesktopIcon::LayoutGrid,
            DesktopIcon::Save,
            DesktopIcon::Search,
            DesktopIcon::Trash,
        ]
        .map(|icon| {
            let image = renderer.render_single_frame(icon.svg(), 1.).unwrap();
            let pixels = image.as_bytes(0).unwrap().to_vec();
            let (rgba, _) = pixels.as_chunks::<4>();
            assert!(rgba.iter().any(|pixel| pixel[3] > 0));
            pixels
        });
        for (index, icon) in icons.iter().enumerate() {
            assert!(!icons[..index].contains(icon));
        }
    }
}
