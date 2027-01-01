//! The command, which selects by the CPU's evaluation of the rules
//! (`AttributeFilter::hits`), and its settings, which are the panel's too.

use gw_core::attributes::{Attribute, AttributeFilter, MAX_RULES, References, Rule};
use gw_core::bits::bit;
use gw_core::{Edit, SelectionMode, Splats};
use gw_plugin_headless::glam::Vec3;
use gw_plugin_headless::serde::{Deserialize, Serialize};
use gw_plugin_headless::{
    Check, Command, CommandAbout, CommandInput, CommandPlace, JobOutput, Message, Param,
    ParamChoice, ParamKind, ParamRange, ParamValues, Run, from_values, gw_core, to_values,
};

/// The command's name, and the panel's title.
pub(crate) const TITLE: &str = "Select by Attributes";

/// What's selected, and how. Its values as files have them are [`Given`]'s.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(
    crate = "gw_plugin_headless::serde",
    try_from = "Given",
    into = "Given"
)]
pub(crate) struct Settings {
    pub rules: Vec<Rule>,
    /// `up` isn't a setting: it's the scene's.
    pub references: References,
    pub mode: SelectionMode,
}

impl Settings {
    pub(crate) fn filter(&self) -> AttributeFilter {
        AttributeFilter {
            rules: self.rules.clone(),
            references: self.references,
        }
    }
}

/// The values of the command's parameters ([`PARAMS`] says what each is).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(crate = "gw_plugin_headless::serde")]
struct Given {
    mode: String,
    rules: Vec<GivenRule>,
    center: [f32; 3],
    color: [f32; 3],
    ignore_brightness: bool,
}

/// A [`Rule`], whose ends are left out where they're the attribute's limits:
/// an unbounded one's (`OPEN`) is no number to write.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(crate = "gw_plugin_headless::serde")]
struct GivenRule {
    attribute: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max: Option<f32>,
    #[serde(default)]
    invert: bool,
}

/// The modes by their ids.
const MODES: [(&str, SelectionMode); 4] = [
    ("set", SelectionMode::Set),
    ("add", SelectionMode::Add),
    ("subtract", SelectionMode::Subtract),
    ("intersect", SelectionMode::Intersect),
];

impl From<Settings> for Given {
    fn from(settings: Settings) -> Self {
        let mode = MODES.iter().find(|(_, mode)| *mode == settings.mode);
        let rule = |rule: &Rule| {
            let [min, max] = rule.attribute.limits();
            GivenRule {
                attribute: rule.attribute.id().into(),
                min: (rule.min != min).then_some(rule.min),
                max: (rule.max != max).then_some(rule.max),
                invert: rule.invert,
            }
        };
        Self {
            mode: mode.map_or("set", |(id, _)| id).into(),
            rules: settings.rules.iter().map(rule).collect(),
            center: settings.references.center.to_array(),
            color: settings.references.color.to_array(),
            ignore_brightness: settings.references.lightness == 0.0,
        }
    }
}

impl TryFrom<Given> for Settings {
    type Error = String;

    fn try_from(given: Given) -> Result<Self, String> {
        let mode = MODES.iter().find(|(id, _)| *id == given.mode);
        let rule = |rule: &GivenRule| {
            let id = &rule.attribute;
            let attribute = Attribute::ALL.into_iter().find(|a| a.id() == id);
            let attribute = attribute.ok_or_else(|| format!("no attribute {id}"))?;
            let [min, max] = attribute.limits();
            Ok(Rule {
                invert: rule.invert,
                ..Rule::new(attribute, rule.min.unwrap_or(min), rule.max.unwrap_or(max))
            })
        };
        let rules: Result<_, String> = given.rules.iter().map(rule).collect();
        Ok(Self {
            rules: rules?,
            references: References {
                center: given.center.into(),
                color: given.color.into(),
                lightness: if given.ignore_brightness { 0.0 } else { 1.0 },
                ..References::default()
            },
            mode: mode.ok_or_else(|| format!("no mode {}", given.mode))?.1,
        })
    }
}

/// The attributes, for a rule to choose from.
const ATTRIBUTES: [ParamChoice<'_>; Attribute::COUNT] = {
    let mut choices = [ParamChoice {
        id: "",
        name: "",
        hint: "",
    }; Attribute::COUNT];
    // A `const` can't run a `for` loop, which calls an iterator's methods.
    let mut i = 0;
    while i < choices.len() {
        let attribute = Attribute::ALL[i];
        choices[i] = ParamChoice {
            id: attribute.id(),
            name: attribute.label(),
            hint: attribute.description(),
        };
        i += 1;
    }
    choices
};

const RULE: &[Param<'_>] = &[
    Param::new("attribute", "Attribute", ParamKind::Choice(&ATTRIBUTES)),
    Param {
        hint: "The lowest value that passes. Without it there's no lower limit.",
        optional: true,
        ..Param::new("min", "From", ParamKind::Number(ParamRange::ANY))
    },
    Param {
        hint: "The highest value that passes. Without it there's no upper limit. For a hue, \
               it may be below the lowest: 330 to 30 is reds.",
        optional: true,
        ..Param::new("max", "To", ParamKind::Number(ParamRange::ANY))
    },
    Param {
        hint: "Pass the splats outside the range instead.",
        optional: true,
        ..Param::new("invert", "Invert", ParamKind::Switch)
    },
];

const PARAMS: &[Param<'_>] = &[
    Param {
        hint: "The splats that pass every one of these are selected.",
        ..Param::new(
            "rules",
            "Rules",
            ParamKind::List {
                of: RULE,
                max: MAX_RULES,
            },
        )
    },
    Param {
        hint: "What they do to the splats selected before.",
        ..Param::new(
            "mode",
            "Mode",
            ParamKind::Choice(&[
                ParamChoice {
                    id: "set",
                    name: "Set",
                    hint: "Replaces the selection.",
                },
                ParamChoice {
                    id: "add",
                    name: "Add",
                    hint: "Adds to the selection.",
                },
                ParamChoice {
                    id: "subtract",
                    name: "Subtract",
                    hint: "Takes them out of the selection.",
                },
                ParamChoice {
                    id: "intersect",
                    name: "Intersect",
                    hint: "Keeps only those selected before too.",
                },
            ]),
        )
    },
    Param {
        hint: "The point a rule on distance measures from.",
        ..Param::new("center", "Center", ParamKind::Point)
    },
    Param {
        hint: "The color a rule on color difference compares with.",
        ..Param::new("color", "Color", ParamKind::Color)
    },
    Param {
        hint: "A rule on color difference compares only hue and colorfulness, so shaded and \
               lit parts match.",
        ..Param::new("ignore_brightness", "Ignore brightness", ParamKind::Switch)
    },
];

/// The command.
pub(crate) struct SelectByAttributes;

impl Command for SelectByAttributes {
    fn about(&self) -> CommandAbout<'_> {
        CommandAbout {
            icon: "sliders-horizontal",
            description: "Selects the active layer's splats whose color, opacity, size, shape \
                          or position pass every rule.",
            ..CommandAbout::new("select-by-attributes", TITLE, CommandPlace::Own)
        }
    }

    fn params(&self) -> &[Param<'_>] {
        PARAMS
    }

    fn defaults(&self) -> ParamValues {
        to_values(&Settings::default())
    }

    fn check(&self, input: &CommandInput<'_>, values: &ParamValues) -> Check {
        match from_values::<Settings>(values) {
            Err(why) => Check::unless(false, &why),
            Ok(settings) if !settings.filter().is_active() => {
                Check::unless(false, "Add a rule that some splats don't pass.")
            }
            Ok(_) => Check::unless(input.active_splat_layer().is_some(), "Pick a splat layer."),
        }
    }

    fn run(&self, input: &CommandInput<'_>, values: &ParamValues) -> Result<Run, Message> {
        let Settings {
            rules,
            references,
            mode,
        } = from_values(values)?;
        let doc = input.document();
        let layer = input.active_splat_layer().ok_or("Pick a splat layer.")?;
        let up: Vec3 = doc.up_axis().direction();
        let filter = AttributeFilter {
            rules,
            references: References { up, ..references },
        };
        let doc = doc.snapshot();
        Ok(Run::job(move |_| {
            let hits = filter.hits(&doc);
            let passing: Vec<u32> = (0..doc.states().len())
                .filter(|&i| bit(&hits, i) && usize::from(doc.layer_of()[i]) == layer)
                .map(|i| i as u32)
                .collect();
            let message = format!(
                "{} splats pass the rules.",
                gw_core::maths::format_count(passing.len())
            );
            let splats = Splats::Indices(passing);
            Ok(JobOutput {
                message,
                ..JobOutput::edit(TITLE, Edit::Select { splats, mode })
            })
        }))
    }
}

#[cfg(test)]
mod tests {
    use gw_core::progress::Progress;
    use gw_core::{Document, History, Named, SplatCloud};
    use gw_plugin_headless::{command_problems, command_values, values_from_text};

    use super::*;

    #[test]
    fn its_parameters_and_defaults_agree() {
        assert_eq!(command_problems(&SelectByAttributes), Vec::<String>::new());
    }

    #[test]
    fn settings_read_back_as_written() {
        let settings = Settings {
            rules: vec![
                Rule::new(Attribute::Hue, 330.0, 30.0),
                Rule::open(Attribute::Height),
                Rule {
                    invert: true,
                    ..Rule::new(Attribute::Size, 0.5, Attribute::Size.limits()[1])
                },
            ],
            references: References {
                lightness: 0.0,
                center: Vec3::new(1.0, 2.0, 3.0),
                ..References::default()
            },
            mode: SelectionMode::Subtract,
        };
        assert_eq!(from_values(&to_values(&settings)), Ok(settings));
    }

    #[test]
    fn it_selects_the_splats_that_pass() {
        let mut cloud = SplatCloud::with_capacity(4, 0);
        for k in 0..4 {
            cloud.positions.push([k as f32, 0.0, 0.0]);
            cloud.scales.push([0.0; 3]);
            cloud.rotations.push([1.0, 0.0, 0.0, 0.0]);
            cloud.opacities.push(0.0);
            cloud.sh_dc.push([0.0; 3]);
        }
        let mut doc = Document::new(cloud, "row");
        let text = r#"{"center": [3, 0, 0], "rules": [{"attribute": "distance", "max": 1.5}]}"#;
        let given = values_from_text(PARAMS, text).expect("JSON");
        let values = command_values(&SelectByAttributes, &given).expect("fits");
        let run = SelectByAttributes.run(&CommandInput::new(&doc), &values);
        let Ok(Run::Job(work)) = run else {
            panic!("no job");
        };
        let (name, edit) = work(&Progress::default())
            .ok()
            .and_then(|o| o.edit)
            .expect("an edit");
        let named = Named::new(name, edit, &doc);
        History::default().apply(&mut doc, named).expect("applies");
        assert_eq!(doc.selected_indices(), [2, 3]);
    }
}
