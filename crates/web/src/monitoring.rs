//! Read-only monitoring panels. Aggregate once per successful refresh, never per repaint.
use super::*;

const REFRESH: u64 = 30;

#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum Panel {
    #[default]
    Overview,
    Users,
    Data,
}

#[derive(Default)]
pub(super) struct Dashboard {
    month: bool,
    metric: usize,
    week: Period,
    long: Period,
    owners: usize,
    near_limit: usize,
    inventory: Inventory,
    pub(super) filter: Option<Filter>,
}

#[derive(Default)]
struct Period {
    daily: Vec<[u64; 3]>,
    // Monday first. Each cell has the same three categories as the daily bars.
    week: [[[u64; 3]; 24]; 7],
    totals: [u64; 3],
    today: u64,
}

impl Period {
    fn new(activity: &Activity, days: u64) -> Self {
        let today = net::local_clock(activity.at) / DAY;
        let mut period = Self { today, daily: vec![[0; 3]; days.min(activity.days) as usize], ..Default::default() };
        for &(at, actions) in &activity.hours {
            let local = net::local_clock(at);
            let day = local / DAY;
            let Some(age) = today.checked_sub(day) else { continue };
            let Some(row) = period.daily.iter_mut().rev().nth(age as usize) else { continue };
            let cell = &mut period.week[((day + 3) % 7) as usize][(local % DAY / HOUR) as usize];
            for (i, n) in [actions.sign_ins, actions.shares, actions.reads].into_iter().enumerate() {
                period.totals[i] += n;
                row[i] += n;
                cell[i] += n;
            }
        }
        period
    }
}

#[derive(Default, Clone, Copy)]
struct Group {
    count: usize,
    bytes: u64,
}

#[derive(Default)]
struct Inventory {
    at: u64,
    files: u64,
    anonymous: Group,
    kind: [Group; 4],
    expiry: [Group; 5],
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Filter {
    Kind(usize),
    Expiry(usize),
}

fn kind(what: What) -> usize {
    match what {
        What::Files => 0,
        What::Received => 1,
        What::Text => 2,
        What::Request => 3,
    }
}

fn expiry(h: &Held, at: u64) -> usize {
    if !h.finished {
        return 4;
    }
    let left = h.expires.saturating_sub(at);
    [DAY, 7 * DAY, 30 * DAY].partition_point(|&limit| left > limit)
}

impl Dashboard {
    pub(super) fn update(&mut self, o: &Overview, rows: &[Held]) {
        self.owners = o.people.iter().filter(|p| p.transfers > 0).count();
        self.near_limit = o
            .people
            .iter()
            .filter(|p| {
                let used = p.used.saturating_sub(p.legacy_used);
                p.most.is_some_and(|limit| limit > 0 && used as u128 * 10 >= limit as u128 * 9)
            })
            .count();
        self.week = o.activity.as_ref().map(|a| Period::new(a, 7)).unwrap_or_default();
        self.long = o.activity.as_ref().map(|a| Period::new(a, 30)).unwrap_or_default();
        let at = o.activity.as_ref().map_or_else(net::now, |a| a.at);
        let mut inventory = Inventory { at, ..Default::default() };
        for h in rows {
            if h.anonymous {
                inventory.anonymous.count += 1;
                inventory.anonymous.bytes = inventory.anonymous.bytes.saturating_add(h.size);
            }
            inventory.files += h.files as u64;
            for g in [&mut inventory.kind[kind(h.what)], &mut inventory.expiry[expiry(h, at)]] {
                g.count += 1;
                g.bytes = g.bytes.saturating_add(h.size);
            }
        }
        self.inventory = inventory;
    }

    pub(super) fn matches(&self, h: &Held) -> bool {
        match self.filter {
            None => true,
            Some(Filter::Kind(k)) => kind(h.what) == k,
            Some(Filter::Expiry(k)) => expiry(h, self.inventory.at) == k,
        }
    }
}

pub(super) fn due(ui: &Ui, checked: u64) -> bool {
    let elapsed = net::now().saturating_sub(checked);
    if elapsed < REFRESH {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(REFRESH - elapsed));
    }
    elapsed >= REFRESH && net::visible()
}

pub(super) fn show(ui: &mut Ui, v: &View, s: &mut State, o: &Overview) -> bool {
    let labels =
        [(Panel::Overview, v.t("admin.overview").into()), (Panel::Users, v.t("admin.users").into()), (Panel::Data, v.t("admin.data").into())];
    let stamp = s.said.get(&v.words, s.updated, 4, || format!("{}:{:02}", v.words.time(s.updated), s.updated % 60));
    let updated = v.words.with("admin.updated", &[&stamp]);
    let (_, manual) = sides(
        ui,
        360.0,
        |ui| {
            ui.set_max_width(ui.available_width().min(430.0));
            segments(ui, &mut s.panel, &labels)
        },
        |ui| {
            fine(ui, updated);
            Button::new(v.t(if s.loading { "admin.loading" } else { "admin.refresh" })).small().on(!s.loading).show(ui).clicked()
        },
    );
    ui.add_space(16.0);
    let due = due(ui, s.checked);
    let d = &mut s.dashboard;
    let size = |bytes| v.words.size(bytes);
    match s.panel {
        Panel::Overview => {
            figures(
                ui,
                v,
                [
                    ("admin.used", size(o.used)),
                    ("admin.active", o.transfers.to_string()),
                    ("admin.known", o.people.len().to_string()),
                    ("admin.waiting", (o.wishes.len() + o.rooms.len()).to_string()),
                ],
            );
            pair(ui, &[1.7, 1.0], |ui, i| {
                if i == 0 {
                    trend(ui, v, &d.week, &mut s.said);
                } else {
                    capacity(ui, v, o);
                }
            });
        }
        Panel::Users => {
            figures(
                ui,
                v,
                [
                    ("admin.known", o.people.len().to_string()),
                    ("admin.sessions", o.signed_in.map_or_else(|| "–".into(), |n| n.to_string())),
                    ("admin.owners", d.owners.to_string()),
                    ("admin.nearLimit", d.near_limit.to_string()),
                ],
            );
            if d.long.daily.len() > d.week.daily.len() {
                let choices = [(false, v.words.keep(7 * DAY)), (true, v.words.keep(d.long.daily.len() as u64 * DAY))];
                ui.scope(|ui| {
                    ui.set_max_width(ui.available_width().min(284.0));
                    segments(ui, &mut d.month, &choices);
                });
                ui.add_space(12.0);
            }
            let period = if d.month { &d.long } else { &d.week };
            if period.totals.iter().any(|&n| n > 0) {
                heatmap(ui, v, period, &mut d.metric);
                ui.add_space(16.0);
            }
            trend(ui, v, period, &mut s.said);
            ui.add_space(16.0);
            Admin::most(ui, v, s, o);
        }
        Panel::Data => {
            if !s.inventory_current {
                if s.failed.is_none() {
                    fine(ui, v.t("admin.loading"));
                    return true;
                }
                return due || manual;
            }
            let inv = &d.inventory;
            figures(
                ui,
                v,
                [
                    ("admin.used", size(o.used)),
                    ("admin.fileCount", inv.files.to_string()),
                    ("admin.going", size(inv.expiry[0].bytes)),
                    ("admin.inProgress", inv.expiry[4].count.to_string()),
                ],
            );
            if inv.anonymous.count > 0 {
                fine(ui, v.words.with("anonymousTotal", &[&inv.anonymous.count.to_string(), &size(inv.anonymous.bytes)]));
                ui.add_space(12.0);
            }
            let mut selected = None;
            pair(ui, &[1.0, 1.0], |ui, i| {
                let group = if i == 0 {
                    breakdown(ui, v, Breakdown::Kinds, &inv.kind, d.filter)
                } else {
                    breakdown(ui, v, Breakdown::Expiry, &inv.expiry, d.filter)
                };
                if group.is_some() {
                    selected = group;
                }
            });
            if let Some(filter) = selected {
                d.filter = (d.filter != Some(filter)).then_some(filter);
                s.transfers = d.filter.map(|_| MANY);
                s.find.clear();
            }
            ui.add_space(16.0);
            if let Some(filter) = d.filter {
                row(ui, 12.0, |ui| {
                    text(ui, v.t(filter.key()), bold(FINE), pal().deep);
                    if link(ui, v.t("admin.clearFilter"), FINE).clicked() {
                        d.filter = None;
                    }
                });
                ui.add_space(8.0);
            }
            Admin::transfers(ui, v, s);
            ui.add_space(16.0);
            Admin::storage(ui, v, s, o);
        }
    }
    due || manual
}

fn pair(ui: &mut Ui, weights: &[f32; 2], mut body: impl FnMut(&mut Ui, usize)) {
    if narrow(ui) {
        body(ui, 0);
        ui.add_space(16.0);
        body(ui, 1);
    } else {
        beside(ui, 16.0, weights, body);
    }
}

fn figures(ui: &mut Ui, v: &View, items: [(&str, String); 4]) {
    sheet(ui, |ui| {
        let cols = if narrow(ui) { 2 } else { 4 };
        for (i, chunk) in items.chunks(cols).enumerate() {
            if i > 0 {
                part_line(ui);
            }
            let r = beside(ui, 0.0, &vec![1.0; cols], |ui, n| {
                pad(ui, if phone(ui) { 12.0 } else { 20.0 }, 14.0, |ui| {
                    text(ui, &chunk[n].1, bold(if phone(ui) { 23.0 } else { 29.0 }), pal().deep);
                    fine(ui, v.t(chunk[n].0));
                });
            });
            for n in 1..cols {
                ui.painter().vline(r.left() + r.width() * n as f32 / cols as f32, r.y_range().shrink(14.0), Stroke::new(1.0, pal().part_line));
            }
        }
    });
    ui.add_space(16.0);
}

fn capacity(ui: &mut Ui, v: &View, o: &Overview) {
    sheet(ui, |ui| {
        let total = v.words.with("admin.ofDisk", &[&v.words.size(o.disk)]);
        sheet_head(ui, v.t("admin.disk"), &total, |_| {});
        let color = if full(o) >= o.limits.warn_at.into() { pal().accent } else { pal().sky };
        middle(ui, 130.0, |ui| {
            let occupied = o.disk.saturating_sub(o.free);
            donut(
                ui,
                130.0,
                o.disk as f64,
                &[(v.words.size(occupied), occupied as f64, color)],
                &format!("{}%", full(o)),
                v.t("admin.occupied"),
            );
        });
        ui.add_space(14.0);
        for (key, bytes) in [("admin.free", o.free), ("admin.going", o.going)] {
            part(ui, 20.0, 10.0, |ui| {
                sides(ui, 124.0, |ui| fine(ui, v.t(key)), |ui| text(ui, v.words.size(bytes), bold(FINE), pal().ink));
            });
        }
    });
}

fn categories(v: &View) -> [(&str, Color32); 3] {
    [(v.t("admin.signIns"), pal().sky), (v.t("admin.shares"), pal().good), (v.t("admin.reads"), pal().violet)]
}

fn trend(ui: &mut Ui, v: &View, period: &Period, said: &mut Said) {
    sheet(ui, |ui| {
        let days = period.daily.len();
        let span = if days == 0 { String::new() } else { v.words.keep(days as u64 * DAY) };
        sheet_head(ui, v.t("admin.activity"), &span, |_| {});
        let max = period.daily.iter().map(|d| d.iter().sum::<u64>()).max().unwrap_or(0);
        if max == 0 {
            nothing(ui, v.t(if days == 0 { "admin.noHistory" } else { "admin.quiet" }));
            return;
        }
        let labels = categories(v);
        pad(ui, 20.0, 0.0, |ui| {
            row(ui, 18.0, |ui| {
                for (i, (name, color)) in labels.iter().enumerate() {
                    rich(
                        ui,
                        &[
                            ("●  ", font(FINE), *color),
                            (&format!("{}  ", period.totals[i]), bold(USUAL), pal().ink),
                            (name, font(FINE), pal().soft),
                        ],
                    );
                }
            });
            ui.add_space(12.0);
            let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 184.0), Sense::hover());
            let p = ui.painter();
            let top = max.div_ceil(2) * 2;
            let left = r.left() + wide_of(ui, &top.to_string(), font(FINE)) + 12.0;
            let plot = Rect::from_min_max(pos2(left, r.top() + 10.0), r.max - vec2(0.0, 28.0));
            for n in 0..=2 {
                let y = plot.bottom() - n as f32 * plot.height() / 2.0;
                p.hline(plot.x_range(), y, Stroke::new(1.0, pal().track));
                p.text(pos2(left - 10.0, y), Align2::RIGHT_CENTER, (top / 2 * n).to_string(), font(FINE), pal().soft);
            }
            let step = plot.width() / days as f32;
            let width = (step * 0.65).min(46.0);
            let date = |i: usize| noon((period.today + 1 - (days - i) as u64) * DAY);
            let over = response.hover_pos().filter(|pos| plot.contains(*pos)).map(|pos| ((pos.x - left) / step) as usize);
            let mut description = Vec::new();
            for (i, values) in period.daily.iter().enumerate() {
                let x = left + step * (i as f32 + 0.5);
                let mut y = plot.bottom();
                let mut words = vec![said.short_day(&v.words, date(i))];
                for (n, &(name, color)) in values.iter().zip(&labels) {
                    let h = *n as f32 / top as f32 * plot.height();
                    if h > 0.0 {
                        let bar = Rect::from_min_max(pos2(x - width / 2.0, y - h), pos2(x + width / 2.0, y));
                        p.rect_filled(bar, 2, if over.is_none_or(|j| i == j) { color } else { color.gamma_multiply(0.55) });
                    }
                    y -= h;
                    words.push(format!("{name}  {n}"));
                }
                description.push(words.join("\n"));
            }
            let y = r.bottom() - 9.0;
            if days <= 7 && step >= 82.0 {
                for i in 0..days {
                    let x = left + step * (i as f32 + 0.5);
                    let label = if i + 1 == days { v.t("admin.today").into() } else { said.short_day(&v.words, date(i)) };
                    p.text(pos2(x, y), Align2::CENTER_CENTER, label, font(FINE), pal().soft);
                }
            } else {
                if days > 1 {
                    p.text(pos2(left, y), Align2::LEFT_CENTER, said.short_day(&v.words, date(0)), font(FINE), pal().soft);
                }
                if days >= 5 && plot.width() >= 320.0 {
                    p.text(pos2(plot.center().x, y), Align2::CENTER_CENTER, said.short_day(&v.words, date(days / 2)), font(FINE), pal().soft);
                }
                p.text(pos2(plot.right(), y), Align2::RIGHT_CENTER, v.t("admin.today"), font(FINE), pal().soft);
            }
            response.widget_info(|| WidgetInfo::labeled(Role::Image, true, description.join("\n")));
            if let Some(words) = over.and_then(|i| description.get(i)) {
                response.on_hover_text(words);
            }
        });
        ui.add_space(14.0);
    });
}

fn heatmap(ui: &mut Ui, v: &View, period: &Period, metric: &mut usize) {
    sheet(ui, |ui| {
        sheet_head(ui, v.t("admin.byHour"), v.t("admin.localTime"), |_| {});
        pad(ui, 20.0, 0.0, |ui| {
            let labels = categories(v);
            let mut options = vec![(0, v.t("admin.allActions").into())];
            options.extend(labels.iter().enumerate().map(|(i, label)| (i + 1, label.0.into())));
            segments(ui, metric, &options);
            ui.add_space(16.0);
            let count = |values: &[u64; 3]| if *metric == 0 { values.iter().sum() } else { values[*metric - 1] };
            let (peak, high) = period.week.iter().flatten().map(count).enumerate().max_by_key(|&(_, n)| n).unwrap();
            if high == 0 {
                fine(ui, v.t("admin.quiet"));
                ui.add_space(14.0);
                return;
            }
            let weekdays: Vec<_> = v.t("admin.weekdays").split_whitespace().collect();
            let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 196.0), Sense::hover());
            let p = ui.painter();
            let left = r.left() + widest(ui, weekdays.iter().copied()) + 12.0;
            let step = (r.right() - left) / 24.0;
            let color = if *metric == 0 { pal().sky } else { labels[*metric - 1].1 };
            for h in (0..24).step_by(if step < 16.0 { 4 } else { 2 }) {
                p.text(pos2(left + (h as f32 + 0.5) * step, r.top() + 8.0), Align2::CENTER_CENTER, format!("{h:02}"), font(13.0), pal().soft);
            }
            let mut hover = None;
            let mut description = Vec::new();
            for (day, hours) in period.week.iter().enumerate() {
                let y = r.top() + 24.0 + day as f32 * 24.0;
                p.text(pos2(r.left(), y + 12.0), Align2::LEFT_CENTER, weekdays[day], font(FINE), pal().soft);
                for (hour, values) in hours.iter().enumerate() {
                    let n = count(values);
                    let rect = Rect::from_min_size(pos2(left + step * hour as f32, y), vec2(step, 24.0));
                    let fill = if n == 0 { pal().track } else { color.gamma_multiply(0.25 + 0.75 * (n as f32 / high as f32).sqrt()) };
                    p.rect_filled(rect.shrink2(vec2((step / 10.0).min(2.0), 1.5)), 3, fill);
                    if response.hover_pos().is_some_and(|pos| rect.contains(pos)) {
                        hover = Some(day * 24 + hour);
                    }
                    if n > 0 {
                        description.push(format!("{} {hour:02}:00  {n}", weekdays[day]));
                    }
                }
            }
            response.widget_info(|| WidgetInfo::labeled(Role::Image, true, description.join("\n")));
            let i = hover.unwrap_or(peak);
            let (day, h) = (i / 24, i % 24);
            let n = count(&period.week[day][h]);
            let title = if hover.is_none() { v.t("admin.peak") } else { &options[*metric].1 };
            row(ui, 10.0, |ui| {
                fine(ui, title);
                text(ui, format!("{}  {h:02}:00–{:02}:00  ·  {n}", weekdays[day], h + 1), bold(FINE), pal().deep);
            });
            ui.add_space(14.0);
        });
        sheet_foot(ui, v.t("admin.includes"));
    });
}

impl Filter {
    fn key(self) -> &'static str {
        match self {
            Self::Kind(i) => ["admin.fileCount", "admin.isReceived", "admin.isText", "admin.isRequest"][i],
            Self::Expiry(i) => ["admin.nextDay", "admin.nextWeek", "admin.nextMonth", "admin.later", "admin.inProgress"][i],
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Breakdown {
    Kinds,
    Expiry,
}

fn breakdown(ui: &mut Ui, v: &View, chart: Breakdown, groups: &[Group], selected: Option<Filter>) -> Option<Filter> {
    let (title, filter): (_, fn(usize) -> Filter) = match chart {
        Breakdown::Kinds => ("admin.mix", Filter::Kind),
        Breakdown::Expiry => ("admin.expiry", Filter::Expiry),
    };
    let measure = |g: &Group| match chart {
        Breakdown::Kinds => g.count as f64,
        Breakdown::Expiry => g.bytes as f64,
    };
    let mut clicked = None;
    sheet(ui, |ui| {
        sheet_head(ui, v.t(title), v.t("admin.countSize"), |_| {});
        let total = groups.iter().map(measure).sum::<f64>().max(1.0);
        for (i, g) in groups.iter().enumerate() {
            let choice = filter(i);
            let label = v.t(choice.key());
            part(ui, 20.0, 9.0, |ui| {
                sides(
                    ui,
                    wide_of(ui, label, font(FINE)),
                    |ui| {
                        if g.count == 0 {
                            fine(ui, label);
                        } else if link(ui, label, FINE).clicked() {
                            clicked = Some(choice);
                        }
                    },
                    |ui| {
                        let value = if chart == Breakdown::Kinds && (g.count == 0 || choice == Filter::Kind(kind(What::Request))) {
                            g.count.to_string()
                        } else {
                            format!("{}  ·  {}", g.count, v.words.size(g.bytes))
                        };
                        text(ui, value, bold(FINE), pal().ink);
                    },
                );
                ui.add_space(5.0);
                bar(ui, (measure(g) / total) as f32, selected == Some(choice));
            });
        }
        if chart == Breakdown::Kinds {
            sheet_foot(ui, v.t("admin.mixHelp"));
        }
    });
    clicked
}
