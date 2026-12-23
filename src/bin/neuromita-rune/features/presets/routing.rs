use super::Popup;
use neuromita::generation::openrouter_routing::{
    DataCollection, MaxPrice, OpenRouterRouting, ProviderSort,
};
use rune::TextEdit;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Field {
    Order,
    Only,
    Ignore,
    Quantizations,
    Prompt,
    Completion,
    Request,
    Image,
}
const FIELDS: [Field; 8] = [
    Field::Order,
    Field::Only,
    Field::Ignore,
    Field::Quantizations,
    Field::Prompt,
    Field::Completion,
    Field::Request,
    Field::Image,
];
impl Field {
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Order => "order",
            Self::Only => "only",
            Self::Ignore => "ignore",
            Self::Quantizations => "quantizations",
            Self::Prompt => "prompt",
            Self::Completion => "completion",
            Self::Request => "request",
            Self::Image => "image",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Choice {
    Sort,
    DataCollection,
}
#[derive(Clone, Copy)]
pub(crate) enum Flag {
    Enabled,
    TailSystem,
    Fallbacks,
    RequireParameters,
    Zdr,
}

pub(crate) struct RoutingDraft {
    policy: OpenRouterRouting,
    fields: BTreeMap<Field, TextEdit>,
    sort_select: Popup,
    data_select: Popup,
}
impl Default for RoutingDraft {
    fn default() -> Self {
        let mut draft = Self {
            policy: Default::default(),
            fields: FIELDS.into_iter().map(|f| (f, TextEdit::new(""))).collect(),
            sort_select: Default::default(),
            data_select: Default::default(),
        };
        draft.load(None);
        draft
    }
}
impl RoutingDraft {
    pub fn load(&mut self, policy: Option<&OpenRouterRouting>) {
        self.policy = policy.cloned().unwrap_or_default();
        let p = &self.policy;
        let value = |n: Option<f64>| n.map(|v| v.to_string()).unwrap_or_default();
        for (f, v) in [
            (Field::Order, p.order.join(", ")),
            (Field::Only, p.only.join(", ")),
            (Field::Ignore, p.ignore.join(", ")),
            (Field::Quantizations, p.quantizations.join(", ")),
            (Field::Prompt, value(p.max_price.prompt)),
            (Field::Completion, value(p.max_price.completion)),
            (Field::Request, value(p.max_price.request)),
            (Field::Image, value(p.max_price.image)),
        ] {
            self.fields.get_mut(&f).unwrap().replace_text(v);
        }
        self.close_popups();
    }
    pub fn close_popups(&mut self) {
        self.sort_select.close();
        self.data_select.close();
    }
    pub(crate) fn field(&self, field: Field) -> &TextEdit {
        &self.fields[&field]
    }
    pub(crate) fn field_mut(&mut self, field: Field) -> Option<&mut TextEdit> {
        self.fields.get_mut(&field)
    }
    pub(crate) fn picker(&self, choice: Choice) -> &Popup {
        match choice {
            Choice::Sort => &self.sort_select,
            Choice::DataCollection => &self.data_select,
        }
    }
    pub(crate) fn picker_mut(&mut self, choice: Choice) -> &mut Popup {
        match choice {
            Choice::Sort => &mut self.sort_select,
            Choice::DataCollection => &mut self.data_select,
        }
    }
    pub fn edit(&self) -> Result<OpenRouterRouting, &'static str> {
        let mut p = self.policy.clone();
        let list = |f| OpenRouterRouting::parse_list(&self.fields[&f].text);
        let price =
            |f| OpenRouterRouting::parse_price(&self.fields[&f].text).map_err(|_| "routing price");
        p.order = list(Field::Order);
        p.only = list(Field::Only);
        p.ignore = list(Field::Ignore);
        p.quantizations = list(Field::Quantizations);
        p.max_price = MaxPrice {
            prompt: price(Field::Prompt)?,
            completion: price(Field::Completion)?,
            request: price(Field::Request)?,
            image: price(Field::Image)?,
            ..p.max_price
        };
        p.validate().map_err(|_| "routing")?;
        Ok(p)
    }
    pub fn dirty(&self, baseline: Option<&OpenRouterRouting>) -> bool {
        self.edit().map_or(true, |draft| baseline != Some(&draft))
    }
    pub(crate) fn flag(&self, f: Flag) -> bool {
        match f {
            Flag::Enabled => self.policy.enabled,
            Flag::TailSystem => self.policy.tail_system_to_user,
            Flag::Fallbacks => self.policy.allow_fallbacks,
            Flag::RequireParameters => self.policy.require_parameters,
            Flag::Zdr => self.policy.zdr,
        }
    }
    pub(crate) fn toggle(&mut self, f: Flag) {
        let value = match f {
            Flag::Enabled => &mut self.policy.enabled,
            Flag::TailSystem => &mut self.policy.tail_system_to_user,
            Flag::Fallbacks => &mut self.policy.allow_fallbacks,
            Flag::RequireParameters => &mut self.policy.require_parameters,
            Flag::Zdr => &mut self.policy.zdr,
        };
        *value = !*value;
    }
    pub(crate) fn choice(&self, f: Choice) -> usize {
        match f {
            Choice::Sort => match self.policy.sort {
                None => 0,
                Some(ProviderSort::Price) => 1,
                Some(ProviderSort::Latency) => 2,
                Some(ProviderSort::Throughput) => 3,
            },
            Choice::DataCollection => match self.policy.data_collection {
                None => 0,
                Some(DataCollection::Allow) => 1,
                Some(DataCollection::Deny) => 2,
            },
        }
    }
    pub(crate) fn choose_at(&mut self, f: Choice, epoch: u64, index: usize) {
        if index
            < match f {
                Choice::Sort => 4,
                Choice::DataCollection => 3,
            }
            && self.picker_mut(f).accept(epoch)
        {
            self.select(f, index);
        }
    }
    fn select(&mut self, f: Choice, index: usize) {
        if index
            >= match f {
                Choice::Sort => 4,
                Choice::DataCollection => 3,
            }
        {
            return;
        }
        match f {
            Choice::Sort => {
                self.policy.sort = [
                    None,
                    Some(ProviderSort::Price),
                    Some(ProviderSort::Latency),
                    Some(ProviderSort::Throughput),
                ][index]
            }
            Choice::DataCollection => {
                self.policy.data_collection = [
                    None,
                    Some(DataCollection::Allow),
                    Some(DataCollection::Deny),
                ][index]
            }
        }
        self.close_popups();
    }
}
