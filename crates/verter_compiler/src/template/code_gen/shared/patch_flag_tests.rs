use crate::ast::types::{ChildrenMode, PropFlag, PropFlags};
use crate::template::oxc::types::{ExpressionFlag, ExpressionFlags};

use super::helpers::{
    PATCH_CLASS, PATCH_FULL_PROPS, PATCH_NEED_HYDRATION, PATCH_PROPS, PATCH_STYLE, PATCH_TEXT,
};

pub(crate) fn assert_patch_flags(compute: fn(PropFlag, ExpressionFlag, ChildrenMode) -> u32) {
    let props = PropFlag::empty();
    let expressions = ExpressionFlag::empty();
    let cases = [
        ("empty", props, expressions, ChildrenMode::Empty, 0),
        (
            "text_only_dynamic",
            props,
            expressions,
            ChildrenMode::TextOnlyDynamic,
            PATCH_TEXT,
        ),
        (
            "text_dynamic_but_all_static_interps",
            props,
            expressions.add(ExpressionFlags::AllInterpolationsStatic),
            ChildrenMode::TextOnlyDynamic,
            0,
        ),
        (
            "dynamic_class",
            props.add(PropFlags::HasDynamicClass),
            expressions,
            ChildrenMode::Empty,
            PATCH_CLASS,
        ),
        (
            "dynamic_class_static_expr",
            props.add(PropFlags::HasDynamicClass),
            expressions.add(ExpressionFlags::StaticClassExpr),
            ChildrenMode::Empty,
            0,
        ),
        (
            "dynamic_style",
            props.add(PropFlags::HasDynamicStyle),
            expressions,
            ChildrenMode::Empty,
            PATCH_STYLE,
        ),
        (
            "dynamic_style_static_expr",
            props.add(PropFlags::HasDynamicStyle),
            expressions.add(ExpressionFlags::StaticStyleExpr),
            ChildrenMode::Empty,
            0,
        ),
        (
            "event_listener",
            props.add(PropFlags::HasEventListener),
            expressions,
            ChildrenMode::Empty,
            PATCH_PROPS,
        ),
        (
            "dynamic_binding",
            props.add(PropFlags::HasDynamicBinding),
            expressions,
            ChildrenMode::Empty,
            PATCH_PROPS,
        ),
        (
            "ref",
            props.add(PropFlags::HasRef),
            expressions,
            ChildrenMode::Empty,
            PATCH_NEED_HYDRATION,
        ),
        (
            "spread_overrides",
            props
                .add(PropFlags::HasBindSpread)
                .add(PropFlags::HasDynamicClass)
                .add(PropFlags::HasEventListener),
            expressions,
            ChildrenMode::Empty,
            PATCH_FULL_PROPS,
        ),
        (
            "on_spread_overrides",
            props.add(PropFlags::HasOnSpread),
            expressions,
            ChildrenMode::Empty,
            PATCH_FULL_PROPS,
        ),
        (
            "spread_with_text",
            props.add(PropFlags::HasBindSpread),
            expressions,
            ChildrenMode::TextOnlyDynamic,
            PATCH_FULL_PROPS | PATCH_TEXT,
        ),
        (
            "spread_with_ref",
            props.add(PropFlags::HasBindSpread).add(PropFlags::HasRef),
            expressions,
            ChildrenMode::Empty,
            PATCH_FULL_PROPS | PATCH_NEED_HYDRATION,
        ),
        (
            "combined_class_style",
            props
                .add(PropFlags::HasDynamicClass)
                .add(PropFlags::HasDynamicStyle),
            expressions,
            ChildrenMode::Empty,
            PATCH_CLASS | PATCH_STYLE,
        ),
        (
            "combined_text_and_props",
            props.add(PropFlags::HasEventListener),
            expressions,
            ChildrenMode::TextOnlyDynamic,
            PATCH_TEXT | PATCH_PROPS,
        ),
        (
            "text_only_static_no_flag",
            props,
            expressions,
            ChildrenMode::TextOnlyStatic,
            0,
        ),
        (
            "static_class_no_flag",
            props.add(PropFlags::HasStaticClass),
            expressions,
            ChildrenMode::Empty,
            0,
        ),
        (
            "all_combined",
            props
                .add(PropFlags::HasDynamicClass)
                .add(PropFlags::HasDynamicStyle)
                .add(PropFlags::HasEventListener)
                .add(PropFlags::HasDynamicBinding)
                .add(PropFlags::HasRef),
            expressions,
            ChildrenMode::TextOnlyDynamic,
            PATCH_TEXT | PATCH_CLASS | PATCH_STYLE | PATCH_PROPS | PATCH_NEED_HYDRATION,
        ),
    ];
    for (name, props, expressions, children, expected) in cases {
        assert_eq!(compute(props, expressions, children), expected, "{name}");
    }
}
