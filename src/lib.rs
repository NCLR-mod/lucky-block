//! 幸运方块 Lucky Block for Horizon / NCLR
//!
//! 按照官方 Lucky Block NeoForge 1.21.6-13.0 版本的贴图、合成表与掉落表移植：
//! 主掉落表、幸运剑、幸运弓、幸运药水、自然生成、英雄村民交易等。

use mod_api::{
    ActiveEffect, ArrowLooseEvent, BreakBlockEvent, Compound, Flow, Heightmap,
    HearsProjectileImpactsEvent, Hooks, ItemCraftedEvent, ItemPart, ItemStack, LivingDeathPostEvent,
    OnLeftClickEntityEvent, PotionSplashEvent, ProjectileImpactEvent, Registrar, RegistrationContext,
    ServerHost, ServerTickEvent, Tag, TradeWithVillagerEvent, UseItemOnBlockEvent, UsePhase,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::cell::Cell;

thread_local! {
    static DROP_AT: Cell<Option<[f64; 3]>> = const { Cell::new(None) };
}

pub const BLOCK_ID: &str = "lucky_block:lucky_block";
const SWORD_ID: &str = "lucky_block:lucky_sword";
const BOW_ID: &str = "lucky_block:lucky_bow";
const POTION_ID: &str = "lucky_block:lucky_potion";
const LUCKY_ZOMBIE: &str = "lucky_block:lucky_zombie";
const LUCKY_VILLAGER: &str = "lucky_block:lucky_villager";

static WORLD_TICKS: AtomicU64 = AtomicU64::new(0);
static SEED: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);

/// 已放置的幸运方块携带的幸运值：`(维度, 坐标, 幸运值)`
static PLACED_LUCK: std::sync::Mutex<Vec<(String, [i32; 3], i32)>> = std::sync::Mutex::new(Vec::new());

const LUCK_MODIFIERS: &[(&str, i32)] = &[
    ("minecraft:diamond", 12),
    ("minecraft:diamond_block", 100),
    ("minecraft:emerald", 8),
    ("minecraft:emerald_block", 80),
    ("minecraft:gold_ingot", 6),
    ("minecraft:gold_block", 60),
    ("minecraft:iron_ingot", 3),
    ("minecraft:iron_block", 30),
    ("minecraft:golden_carrot", 30),
    ("minecraft:golden_apple", 40),
    ("minecraft:enchanted_golden_apple", 100),
    ("minecraft:nether_star", 100),
    ("minecraft:rotten_flesh", -5),
    ("minecraft:spider_eye", -10),
    ("minecraft:fermented_spider_eye", -20),
    ("minecraft:poisonous_potato", -10),
    ("minecraft:pufferfish", -20),
];

fn luck_of_stack(stack: &ItemStack) -> i32 {
    let Some(comps) = stack.components() else { return 0 };
    for (k, v) in comps.as_nbt() {
        if k.to_string_lossy() == "minecraft:custom_data" {
            if let Some(Tag::Int(n)) = v.get("lucky_luck") {
                return *n;
            }
        }
    }
    0
}

fn stack_with_luck(template: &ItemStack, luck: i32) -> ItemStack {
    let mut stack = template.clone();
    let mut data = Compound::new();
    data.insert("lucky_luck".into(), Tag::Int(luck));
    let mut patch = Compound::new();
    patch.insert("minecraft:custom_data".into(), Tag::Compound(data));
    let _ = stack.apply_components(&patch);
    stack
}

fn rand64(salt: u64) -> u64 {
    let s = SEED
        .fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed)
        .wrapping_add(salt);
    let mut x = s ^ (s >> 33);
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    x ^ (x >> 33)
}

fn range(salt: u64, lo: u32, hi: u32) -> u32 {
    if hi <= lo {
        return lo;
    }
    lo + (rand64(salt) % u64::from(hi - lo + 1)) as u32
}

fn frange(salt: u64, lo: f64, hi: f64) -> f64 {
    lo + (rand64(salt) >> 11) as f64 / (1u64 << 53) as f64 * (hi - lo)
}

fn pick(salt: u64, weights: &[u32]) -> usize {
    let total: u32 = weights.iter().sum();
    if total == 0 {
        return 0;
    }
    let mut r = (rand64(salt) % u64::from(total)) as u32;
    for (i, w) in weights.iter().enumerate() {
        if r < *w {
            return i;
        }
        r -= *w;
    }
    weights.len() - 1
}

fn run(host: &mut dyn ServerHost, dim: &str, cmd: &str) {
    let line = format!("execute in {dim} run {cmd}");
    let _ = host.commands().run_command(&line);
}

fn tell(host: &mut dyn ServerHost, dim: &str, who: &str, text: &str, color: &str) {
    let cmd = format!("tellraw {who} {{\"text\":\"[幸运方块] {text}\",\"color\":\"{color}\"}}");
    run(host, dim, &cmd);
}

fn tell_title(host: &mut dyn ServerHost, dim: &str, who: &str, title: &str, color: &str) {
    run(
        host,
        dim,
        &format!("title {who} actionbar {{\"text\":\"{title}\",\"color\":\"{color}\"}}"),
    );
}

fn give(host: &mut dyn ServerHost, dim: &str, item: &str, n: u32) {
    if n <= 0 {
        return;
    }
    if let Some([x, y, z]) = DROP_AT.with(|c| c.get()) {
        run(
            host,
            dim,
            &format!(
                "summon minecraft:item {:.2} {:.2} {:.2} {{Item:{{id:\"{item}\",count:{n}}}}}",
                x, y, z
            ),
        );
        return;
    }
    run(host, dim, &format!("give @p {item} {n}"));
}

fn give_comp(host: &mut dyn ServerHost, dim: &str, item: &str, comps: &str, n: u32) {
    if n <= 0 {
        return;
    }
    if comps.is_empty() {
        give(host, dim, item, n);
    } else if let Some([x, y, z]) = DROP_AT.with(|c| c.get()) {
        run(
            host,
            dim,
            &format!(
                "summon minecraft:item {:.2} {:.2} {:.2} {{Item:{{id:\"{item}\",count:{n},components:{{{comps}}}}}}}",
                x, y, z
            ),
        );
    } else {
        run(host, dim, &format!("give @p {item}[{comps}] {n}"));
    }
}

fn summon(host: &mut dyn ServerHost, dim: &str, kind: &str, x: f64, y: f64, z: f64, nbt: &str) {
    let cmd = if nbt.is_empty() {
        format!("summon {kind} {x:.2} {y:.2} {z:.2}")
    } else {
        format!("summon {kind} {x:.2} {y:.2} {z:.2} {{{nbt}}}")
    };
    run(host, dim, &cmd);
}

fn motion(mx: f64, my: f64, mz: f64) -> String {
    format!("Motion:[{mx:.4}d,{my:.4}d,{mz:.4}d]")
}

fn join_nbt(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(",")
}

/// 在中心附近环形生成 count 个实体
fn spawn_ring(
    host: &mut dyn ServerHost,
    dim: &str,
    cx: f64,
    cy: f64,
    cz: f64,
    kind: &str,
    count: u32,
    radius: f64,
    salt: u64,
    nbt: &str,
) {
    for i in 0..count {
        let a = (i as f64 / count.max(1) as f64) * std::f64::consts::TAU
            + frange(salt ^ (i as u64 * 17), -0.25, 0.25);
        let r = radius * frange(salt ^ (i as u64 * 31 + 5), 0.55, 1.15);
        summon(
            host,
            dim,
            kind,
            cx + a.cos() * r,
            cy + frange(salt ^ (i as u64 * 13 + 3), 0.0, 0.6),
            cz + a.sin() * r,
            nbt,
        );
    }
}

fn has_tag(host: &dyn ServerHost, entity: u32, tag: &str) -> bool {
    let Some(ent) = host.entity(entity) else {
        return false;
    };
    ent.tags(host)
        .is_some_and(|tags| tags.iter().any(|t| t == tag))
}

fn is_air(host: &dyn ServerHost, dim: &str, pos: [i32; 3]) -> bool {
    let Some(level) = host.level(dim) else {
        return false;
    };
    match level.block_state(host, pos) {
        Some(state) => {
            let id = state.block().id(host);
            id == "minecraft:air" || id == "minecraft:cave_air" || id == "minecraft:void_air"
        }
        None => false,
    }
}

fn add_effect(host: &mut dyn ServerHost, target: u32, effect: &str, ticks: i32, amp: i32) {
    let Some(ent) = host.entity(target) else {
        return;
    };
    let Some(lv) = host.living(ent) else {
        return;
    };
    let Some(key) = host.effect_key(effect) else {
        return;
    };
    lv.add_effect(host, &ActiveEffect::new(key, ticks, amp, false, true, true));
}

// =========================================================================
// 幸运剑（官方 sword_drops.txt）
// =========================================================================
struct LuckySword;

#[mod_api::horizon_part]
impl ItemPart for LuckySword {
    fn on_left_click_entity(
        &self,
        host: &mut dyn ServerHost,
        event: &mut OnLeftClickEntityEvent<'_>,
    ) -> Flow {
        sword_proc(host, event.player, event.entity);
        Flow::Continue
    }
}

fn sword_proc(host: &mut dyn ServerHost, player: u128, target_id: i32) {
    let Some(pref) = host.player(player) else {
        return;
    };
    let Some(dim) = pref.dimension(host) else {
        return;
    };
    let dim = dim.to_string();
    let Some(target) = host.entity(target_id as u32) else {
        return;
    };
    let Some(tpos) = target.position(host) else {
        return;
    };
    let Some(eye) = pref.entity().eye_position(host) else {
        return;
    };
    let dir = pref.entity().view_vector(host).unwrap_or([0.0, 0.0, 1.0]);
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2])
        .sqrt()
        .max(1e-6);
    let (ux, uy, uz) = (dir[0] / len, dir[1] / len, dir[2] / len);
    let (px, py, pz) = (eye[0], eye[1], eye[2]);

    // 官方：12 种特效等权，另有 24% 概率什么也不发生
    let weights = [4, 4, 4, 4, 3, 4, 4, 4, 4, 4, 4, 4, 24];
    let roll = pick(0x5A0D ^ target_id as u64, &weights);
    if roll == 12 {
        return;
    }
    let title = match roll {
        0 => "箭雨齐射！",
        1 => "鸡蛋风暴！",
        2 => "TNT 炸弹！",
        3 => "蛛网弹！",
        4 => "烈焰弹！",
        5 => "剧毒！",
        6 => "生命汲取！",
        7 => "致盲与迟缓！",
        8 => "击退冲击波！",
        9 => "击飞！",
        10 => "烈焰环绕！",
        _ => "雷霆一击！",
    };
    tell_title(host, &dim, "@p", &format!("幸运剑：{title}"), "gold");
    match roll {
        0 => {
            for i in 0..24 {
                let sx = frange(0x11 ^ i, -0.18, 0.18);
                let sy = frange(0x12 ^ i, -0.12, 0.15);
                let sz = frange(0x13 ^ i, -0.18, 0.18);
                let vx = (ux + sx) * 2.2;
                let vy = (uy + sy) * 2.2 + 0.15;
                let vz = (uz + sz) * 2.2;
                summon(host, &dim, "minecraft:arrow", px, py - 0.2, pz, &motion(vx, vy, vz));
            }
        }
        1 => {
            for i in 0..10 {
                let sx = frange(0x21 ^ i, -0.2, 0.2);
                let sy = frange(0x22 ^ i, -0.15, 0.2);
                let sz = frange(0x23 ^ i, -0.2, 0.2);
                summon(
                    host,
                    &dim,
                    "minecraft:egg",
                    px,
                    py - 0.2,
                    pz,
                    &motion((ux + sx) * 1.6, (uy + sy) * 1.6 + 0.1, (uz + sz) * 1.6),
                );
            }
        }
        2 => {
            summon(
                host,
                &dim,
                "minecraft:tnt",
                px + ux,
                py,
                pz + uz,
                &join_nbt(&[&motion(ux * 1.2, uy * 1.2 + 0.1, uz * 1.2), "fuse:40s"]),
            );
        }
        3 => {
            run(host, &dim, &format!("setblock {:.0} {:.0} {:.0} minecraft:cobweb replace", tpos[0], tpos[1] + 1.0, tpos[2]));
            run(host, &dim, &format!("fill {:.0} {:.0} {:.0} {:.0} {:.0} {:.0} minecraft:cobweb replace", tpos[0] - 1.0, tpos[1], tpos[2] - 1.0, tpos[0] + 1.0, tpos[1] + 1.0, tpos[2] + 1.0));
        }
        4 => {
            for i in 0..10 {
                let sx = frange(0x41 ^ i, -0.25, 0.25);
                let sz = frange(0x43 ^ i, -0.25, 0.25);
                summon(
                    host,
                    &dim,
                    "minecraft:small_fireball",
                    px,
                    py - 0.2,
                    pz,
                    &motion((ux + sx) * 1.7, (uy + 0.05) * 1.7, (uz + sz) * 1.7),
                );
            }
        }
        5 => add_effect(host, target_id as u32, "minecraft:poison", 100, 2),
        6 => {
            if let Some(lv) = host.living(pref.entity()) {
                let _ = lv.heal(host, 6.0);
            }
            add_effect(host, target_id as u32, "minecraft:regeneration", 200, 1);
        }
        7 => {
            add_effect(host, target_id as u32, "minecraft:blindness", 60, 0);
            add_effect(host, target_id as u32, "minecraft:slowness", 60, 0);
        }
        8 => {
            let Some(level) = host.level(&dim) else { return };
            let min = [tpos[0] - 6.0, tpos[1] - 4.0, tpos[2] - 6.0];
            let max = [tpos[0] + 6.0, tpos[1] + 4.0, tpos[2] + 6.0];
            if let Some(list) = level.entities_in(host, min, max) {
                for e in list {
                    if e.id() == pref.entity().id() {
                        continue;
                    }
                    if let Some(ep) = e.position(host) {
                        let mut dx = ep[0] - tpos[0];
                        let mut dy = ep[1] - tpos[1];
                        let mut dz = ep[2] - tpos[2];
                        let d = (dx * dx + dz * dz).sqrt().max(0.4);
                        dx /= d;
                        dz /= d;
                        dy = 0.35;
                        let _ = e.set_velocity(host, [dx * 1.8, dy * 1.8, dz * 1.8]);
                    }
                }
            }
        }
        9 => {
            let _ = target.set_velocity(host, [0.0, 1.3, 0.0]);
        }
        10 => {
            run(host, &dim, &format!("fill {:.0} {:.0} {:.0} {:.0} {:.0} {:.0} minecraft:fire replace", tpos[0] - 3.0, tpos[1], tpos[2] - 3.0, tpos[0] + 3.0, tpos[1] + 1.0, tpos[2] + 3.0));
            run(host, &dim, &format!("particle minecraft:flame {:.1} {:.1} {:.1} 1.5 0.4 1.5 0.02 300", tpos[0], tpos[1] + 1.0, tpos[2]));
        }
        _ => {
            run(host, &dim, &format!("summon minecraft:lightning_bolt {:.2} {:.2} {:.2}", tpos[0], tpos[1], tpos[2]));
        }
    }
}

// =========================================================================
// 幸运弓（官方 bow_drops.txt）：特殊抛射物 -> projectile_impact 命中结算
// =========================================================================
fn bow_loose(host: &mut dyn ServerHost, event: &mut ArrowLooseEvent<'_>) -> bool {
    if event.stack.item().id(host) != BOW_ID || !event.has_ammo {
        return false;
    }
    let pref = host
        .players()
        .acting_player()
        .or_else(|| host.players().server_players().first().copied());
    let Some(pref) = pref else { return false };
    let Some(dim) = pref.dimension(host) else { return false };
    let dim = dim.to_string();
    let ent = pref.entity();
    let Some(eye) = ent.eye_position(host) else { return false };
    let dir = ent.view_vector(host).unwrap_or([0.0, 0.0, 1.0]);
    let len = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2])
        .sqrt()
        .max(1e-6);
    let (ux, uy, uz) = (dir[0] / len, dir[1] / len, dir[2] / len);
    let sx = eye[0] + ux * 1.2;
    let sy = eye[1] + uy * 1.2 - 0.1;
    let sz = eye[2] + uz * 1.2;

    // 官方：16 种特殊弹等权，普通箭权重 20
    let weights = [4, 4, 4, 4, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 20];
    let roll = pick(0x80B0 ^ (WORLD_TICKS.load(Ordering::Relaxed) << 3), &weights);
    let tag = |name: &str| format!("Tags:[\"luckybow:{name}\"]");
    match roll {
        0 => {
            // arrow cluster
            for i in 0..10 {
                let jx = frange(0x11 ^ i, -0.2, 0.2);
                let jy = frange(0x12 ^ i, -0.15, 0.22);
                let jz = frange(0x13 ^ i, -0.2, 0.2);
                summon(host, &dim, "minecraft:arrow", sx, sy, sz, &motion((ux + jx) * 2.0, (uy + jy) * 2.0 + 0.1, (uz + jz) * 2.0));
            }
            tell_title(host, &dim, "@p", "幸运弓：箭簇齐射！", "gold");
        }
        1 => {
            // arrow stream
            for i in 0..12 {
                let jx = frange(0x21 ^ i, -0.12, 0.12);
                let jy = frange(0x22 ^ i, -0.08, 0.14);
                let jz = frange(0x23 ^ i, -0.12, 0.12);
                summon(host, &dim, "minecraft:arrow", sx, sy, sz, &motion((ux + jx) * 2.2, (uy + jy) * 2.2 + 0.1, (uz + jz) * 2.2));
            }
            tell_title(host, &dim, "@p", "幸运弓：箭流！", "gold");
        }
        2 => launch_tag(host, &dim, "minecraft:snowball", sx, sy, sz, ux, uy, uz, 2.2, &tag("sword")),
        3 => launch_tag(host, &dim, "minecraft:egg", sx, sy, sz, ux, uy, uz, 2.0, &tag("egg")),
        4 => launch_tag(host, &dim, "minecraft:snowball", sx, sy, sz, ux, uy, uz, 2.1, &tag("meteor")),
        5 => launch_tag(host, &dim, "minecraft:fireball", sx, sy, sz, ux, uy, uz, 1.8, &tag("tnt")),
        6 => launch_tag(host, &dim, "minecraft:snowball", sx, sy, sz, ux, uy, uz, 2.0, &tag("drill")),
        7 => {
            let name = if range(0x31, 0, 1) == 0 { "water" } else { "lava" };
            let kind = if name == "water" { "minecraft:snowball" } else { "minecraft:snowball" };
            launch_tag(host, &dim, kind, sx, sy, sz, ux, uy, uz, 1.9, &tag(name));
        }
        8 => launch_tag(host, &dim, "minecraft:snowball", sx, sy, sz, ux, uy, uz, 2.0, &tag("creeper")),
        9 => launch_tag(host, &dim, "minecraft:feather", sx, sy, sz, ux, uy, uz, 2.0, &tag("knockback")),
        10 => launch_tag(host, &dim, "minecraft:egg", sx, sy, sz, ux, uy, uz, 1.7, &tag("monsters")),
        11 => launch_tag(host, &dim, "minecraft:splash_potion", sx, sy, sz, ux, uy, uz, 1.6, &format!("{},Potion:\"minecraft:poison\"", tag("potions"))),
        12 => launch_tag(host, &dim, "minecraft:fireball", sx, sy, sz, ux, uy, uz, 1.8, &tag("fire")),
        13 => launch_tag(host, &dim, "minecraft:snowball", sx, sy, sz, ux, uy, uz, 1.9, &tag("cobweb")),
        _ => return false, // 普通箭：引擎原生发射
    }
    true
}

fn launch_tag(host: &mut dyn ServerHost, dim: &str, kind: &str, x: f64, y: f64, z: f64, ux: f64, uy: f64, uz: f64, speed: f64, tag_nbt: &str) {
    let nbt = join_nbt(&[tag_nbt, &motion(ux * speed, uy * speed + 0.08, uz * speed)]);
    summon(host, dim, kind, x, y, z, &nbt);
    let name = match kind {
        "minecraft:feather" | "minecraft:egg" | "minecraft:snowball" => kind,
        _ => kind,
    };
    // 提示玩家
    let _ = name;
}

fn projectile_tag(host: &dyn ServerHost, projectile: u32) -> Option<String> {
    let ent = host.entity(projectile)?;
    let tags = ent.tags(host)?;
    for t in tags {
        if let Some(rest) = t.strip_prefix("luckybow:") {
            return Some(rest.to_string());
        }
    }
    None
}

fn bow_impact(host: &mut dyn ServerHost, event: &mut ProjectileImpactEvent<'_>) -> Flow {
    // 只处理被幸运弓标记过的抛射物
    let Some(kind) = projectile_tag(host, event.projectile) else {
        return Flow::Continue;
    };
    let dim = event.dimension.to_string();
    let x = event.at[0];
    let y = event.at[1];
    let z = event.at[2];
    let bx = event.block[0];
    let by = event.block[1];
    let bz = event.block[2];
    let fx = event.face[0];
    let fy = event.face[1];
    let fz = event.face[2];
    let mut handled = true;
    match kind.as_str() {
        "sword" => {
            if let Some(hit) = event.entity {
                if let Some(ent) = host.entity(hit) {
                    let owner = host.entity(event.owner);
                    let _ = ent.hurt(host, "minecraft:magic", 10.0, owner, owner);
                    run(host, &dim, &format!("particle minecraft:critical {x:.1} {y:.1} {z:.1} 0.3 0.3 0.3 0.1 12"));
                }
            }
        }
        "egg" => {
            summon(host, &dim, "minecraft:chicken", x, y, z, "");
        }
        "meteor" => {
            summon(host, &dim, "minecraft:tnt", x, y, z, "fuse:2s");
            run(host, &dim, &format!("fill {:.0} {:.0} {:.0} {:.0} {:.0} {:.0} minecraft:fire replace", x - 2.0, y, z - 2.0, x + 2.0, y + 1.0, z + 2.0));
        }
        "tnt" => {
            summon(host, &dim, "minecraft:tnt", x, y, z, "fuse:5s");
        }
        "drill" => {
            let (cx, cz) = (x.floor() as i32, z.floor() as i32);
            let top = y.floor() as i32;
            run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:air replace", cx - 1, top - 12, cz - 1, cx + 1, top, cz + 1));
            run(host, &dim, &format!("particle minecraft:block minecraft:dirt {x:.1} {y:.1} {z:.1} 1.0 1.0 1.0 0.1 200"));
            run(host, &dim, &format!("playsound minecraft:block.gravel.break master @a {x:.1} {y:.1} {z:.1} 2.0 1.0"));
        }
        "water" | "lava" => {
            let fluid = if kind == "water" { "minecraft:water" } else { "minecraft:lava" };
            let (tx, ty, tz) = if event.entity.is_some() {
                (x.floor() as i32, y.floor() as i32, z.floor() as i32)
            } else {
                (bx + fx, by + fy, bz + fz)
            };
            run(host, &dim, &format!("setblock {tx} {ty} {tz} {fluid} replace"));
        }
        "creeper" => {
            summon(host, &dim, "minecraft:creeper", x, y, z, "powered:1b");
            summon(host, &dim, "minecraft:lightning_bolt", x, y, z, "");
        }
        "knockback" => {
            if let Some(level) = host.level(&dim) {
                let min = [x - 4.0, y - 3.0, z - 4.0];
                let max = [x + 4.0, y + 3.0, z + 4.0];
                if let Some(list) = level.entities_in(host, min, max) {
                    for e in list {
                        if e.id() == event.projectile {
                            continue;
                        }
                        if let Some(ep) = e.position(host) {
                            let mut dx = ep[0] - x;
                            let mut dy = ep[1] - y;
                            let mut dz = ep[2] - z;
                            let d = (dx * dx + dz * dz).sqrt().max(0.5);
                            dx /= d;
                            dz /= d;
                            dy = dy / d + 0.4;
                            let _ = e.set_velocity(host, [dx * 2.3, dy * 2.3, dz * 2.3]);
                        }
                    }
                }
            }
            run(host, &dim, &format!("particle minecraft:poof {x:.1} {y:.1} {z:.1} 1.5 1.0 1.5 0.05 200"));
        }
        "monsters" => {
            let kinds = ["minecraft:zombie", "minecraft:skeleton", "minecraft:spider"];
            let n = range(0x7101, 7, 10);
            for i in 0..n {
                let k = kinds[range(0x7102 + i as u64, 0, 2) as usize];
                spawn_ring(host, &dim, x, y, z, k, 1, 2.0, 0x7110 + i as u64, "");
            }
        }
        "potions" => {
            let effs = ["minecraft:poison", "minecraft:weakness", "minecraft:slowness", "minecraft:instant_damage"];
            let e = effs[range(0x7201, 0, 3) as usize];
            let amp = range(0x7202, 0, 2);
            run(host, &dim, &format!("effect give @e[distance=..4,type=!minecraft:item] {e} 1 {amp}"));
            run(host, &dim, &format!("particle minecraft:splash {x:.1} {y:.1} {z:.1} 1.5 0.5 1.5 0.1 100"));
        }
        "fire" => {
            run(host, &dim, &format!("setblock {:.0} {:.0} {:.0} minecraft:lava replace", x, y.floor() + 1.0, z));
            for i in 0..24 {
                let dx = frange(0x7301 ^ i, -3.0, 3.0);
                let dz = frange(0x7303 ^ i, -3.0, 3.0);
                run(host, &dim, &format!("setblock {:.0} {:.0} {:.0} minecraft:fire replace", (x + dx).floor(), (y + 1.0).floor(), (z + dz).floor()));
            }
        }
        "cobweb" => {
            let (cx, cy, cz) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
            run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobweb replace", cx - 1, cy, cz - 1, cx + 1, cy + 1, cz + 1));
        }
        _ => handled = false,
    }
    if handled {
        event.cancelled = true;
        Flow::Cancel
    } else {
        Flow::Continue
    }
}

// =========================================================================
// 幸运药水（官方 potion_drops.txt）
// =========================================================================
fn potion_trigger(host: &mut dyn ServerHost, pos: [f64; 3]) {
    let dim = host.dimension().to_string();
    let (x, y, z) = (pos[0], pos[1], pos[2]);
    let at = format!("execute positioned {x:.2} {y:.2} {z:.2} run ");
    let roll = range(0x9071 ^ (WORLD_TICKS.load(Ordering::Relaxed) << 1), 0, 20);
    match roll {
        0 => {
            // speed + cookies
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:speed 30 2"));
        }
        1 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:strength 30 1"));
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:resistance 30 1"));
            give(host, &dim, "minecraft:iron_sword", 1);
            give(host, &dim, "minecraft:iron_helmet", 1);
            give(host, &dim, "minecraft:iron_chestplate", 1);
            give(host, &dim, "minecraft:iron_leggings", 1);
            give(host, &dim, "minecraft:iron_boots", 1);
        }
        2 => {
            run(host, &dim, &format!("{at}effect give @a[distance=..4] minecraft:instant_health 1 3"));
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:regeneration 15 1"));
            run(host, &dim, &format!("{at}particle minecraft:heart {x:.1} {y:.1} {z:.1} 1.5 0.5 1.5 0.1 100"));
        }
        3 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:jump_boost 30 2"));
            spawn_ring(host, &dim, x, y, z, "minecraft:rabbit", 8, 2.0, 0x9003, "");
        }
        4 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:invisibility 15 0"));
        }
        5 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:health_boost 30 1"));
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:absorption 30 1"));
            run(host, &dim, &format!("{at}summon minecraft:horse ~ ~ ~ {{Tame:1b,SaddleItem:{{id:\"minecraft:saddle\",count:1}}}}"));
        }
        6 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:saturation 30 3"));
            run(host, &dim, &format!("{at}setblock {x:.0} {y:.0} {z:.0} minecraft:cake replace"));
            give(host, &dim, "minecraft:golden_apple", 4);
            give(host, &dim, "minecraft:baked_potato", 16);
        }
        7 => {
            for i in 0..12 {
                let a = frange(0x9007 ^ i, 0.0, std::f64::consts::TAU);
                summon(host, &dim, "minecraft:experience_bottle", x, y + 0.3, z, &motion(a.cos() * 0.5, 0.9, a.sin() * 0.5));
            }
        }
        8 => {
            give(host, &dim, "minecraft:anvil", 1);
            for _ in 0..8 {
                give(host, &dim, "minecraft:enchanted_book", 1);
            }
        }
        9 | 10 => {
            // positive splash potions, just give a few random positive potion items
            let potions = ["minecraft:night_vision", "minecraft:leaping", "minecraft:fire_resistance", "minecraft:swiftness", "minecraft:water_breathing", "minecraft:healing", "minecraft:regeneration", "minecraft:strength"];
            let p = potions[range(0x9010, 0, 7) as usize];
            give_comp(host, &dim, "minecraft:potion", &format!("potion_contents={{potion:\"{p}\"}}"), 4);
        }
        11 => {
            // knockback bad
            if let Some(level) = host.level(&dim) {
                let min = [x - 4.0, y - 3.0, z - 4.0];
                let max = [x + 4.0, y + 3.0, z + 4.0];
                if let Some(list) = level.entities_in(host, min, max) {
                    for e in list {
                        if let Some(ep) = e.position(host) {
                            let mut dx = ep[0] - x;
                            let mut dz = ep[2] - z;
                            let d = (dx * dx + dz * dz).sqrt().max(0.5);
                            dx /= d;
                            dz /= d;
                            let _ = e.set_velocity(host, [dx * 2.5, 1.0, dz * 2.5]);
                        }
                    }
                }
            }
        }
        12 => {
            run(host, &dim, &format!("{at}fill {:.0} {:.0} {:.0} {:.0} {:.0} {:.0} minecraft:fire replace", x - 3.0, y, z - 3.0, x + 3.0, y + 1.0, z + 3.0));
            run(host, &dim, &format!("{at}setblock {x:.0} {y:.0} {z:.0} minecraft:lava replace"));
        }
        13 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:blindness 10 0"));
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:slowness 10 0"));
        }
        14 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:nausea 10 0"));
            run(host, &dim, &format!("{at}effect give @e[distance=..3,type=!minecraft:item] minecraft:hunger 10 8"));
            summon(host, &dim, "minecraft:slime", x, y, z, "Size:2");
        }
        15 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:instant_damage 1 0"));
            for i in 0..6 {
                let a = frange(0x9015 ^ i, 0.0, std::f64::consts::TAU);
                summon(host, &dim, "minecraft:snowball", x, y + 0.2, z, &format!("Tags:[\"luckybow:sword\"],{}", motion(a.cos() * 0.8, 0.9, a.sin() * 0.8)));
            }
        }
        16 => {
            summon(host, &dim, "minecraft:tnt", x, y, z, "fuse:5s");
        }
        17 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:poison 30 0"));
            summon(host, &dim, "minecraft:cave_spider", x + 1.0, y, z, "");
        }
        18 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:weakness 30 0"));
            let kinds = ["minecraft:zombie", "minecraft:skeleton", "minecraft:spider"];
            for i in 0..5 {
                let k = kinds[range(0x9018 + i, 0, 2) as usize];
                spawn_ring(host, &dim, x, y, z, k, 1, 2.2, 0x9020 + i, "");
            }
        }
        19 => {
            run(host, &dim, &format!("{at}effect give @e[distance=..4,type=!minecraft:item] minecraft:wither 30 0"));
            give(host, &dim, "minecraft:bone", 10);
            give(host, &dim, "minecraft:bone_meal", 10);
            give(host, &dim, "minecraft:skeleton_skull", 1);
        }
        _ => {
            let p = if range(0x901F, 0, 1) == 0 { "minecraft:slowness" } else { "minecraft:poison" };
            give_comp(host, &dim, "minecraft:splash_potion", &format!("potion_contents={{potion:\"{p}\"}}"), 4);
        }
    }
}

// =========================================================================
// 自然生成（官方 natural_gen.txt：主世界 1/600，下界 1/35，末地 1/25）
// =========================================================================
fn natural_lucky(host: &mut dyn ServerHost) {
    let t = WORLD_TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    if t % 20 != 0 {
        return;
    }
    let players = host.players().server_players();
    if players.is_empty() {
        return;
    }
    let idx = range(t ^ 0x22, 0, (players.len() as u32).saturating_sub(1)) as usize;
    let p = players[idx.min(players.len() - 1)];
    let Some(dim) = p.dimension(host) else { return };
    let dim = dim.to_string();
    let chance = if dim.contains("nether") {
        35
    } else if dim.contains("the_end") {
        25
    } else {
        600
    };
    if range(t ^ 0x11, 0, chance - 1) != 0 {
        return;
    }
    let Some(ppos) = p.entity().position(host) else { return };
    let ang = range(t ^ 0x33, 0, 359) as f64 * std::f64::consts::PI / 180.0;
    let dist = range(t ^ 0x44, 16, 40) as f64;
    let x = ppos[0] as i32 + (ang.cos() * dist) as i32;
    let z = ppos[2] as i32 + (ang.sin() * dist) as i32;
    let y = if dim.contains("nether") {
        let mut found = None;
        for k in 0..8u64 {
            let yy = ppos[1] as i32 + range(t ^ (0x50 + k), 1, 8) as i32;
            if is_air(host, &dim, [x, yy, z]) {
                found = Some(yy);
                break;
            }
        }
        found
    } else {
        match host.surface_heights(&dim, &[(x, z)], Heightmap::MotionBlocking) {
            Ok(v) => v.into_iter().next().flatten(),
            Err(_) => None,
        }
    };
    let Some(y) = y else { return };
    if y <= -63 || y >= 319 {
        return;
    }
    for dy in 0..3 {
        let yy = y + dy;
        if yy <= -63 || yy >= 319 {
            continue;
        }
        if is_air(host, &dim, [x, yy, z]) && !is_air(host, &dim, [x, yy - 1, z]) {
            run(host, &dim, &format!("setblock {x} {yy} {z} {BLOCK_ID}"));
            break;
        }
    }
}

// =========================================================================
// 主掉落表（官方 drops.txt）
// =========================================================================
pub struct LuckyBlock;

#[derive(Clone, Copy)]
enum Event {
    WoodTools,
    StoneTools,
    GoldTools,
    IronTools,
    DiamondTools,
    LeatherArmor,
    GoldArmor,
    ChainArmor,
    IronArmor,
    DiamondArmor,
    HorseArmor,
    BowArrows,
    Sponge,
    Tnt8,
    Obsidian14,
    EnchTable,
    EndPortalFrames,
    DragonEgg,
    EnderChests,
    Beacon,
    Droppers8,
    Hay8,
    ChestLoot,
    GoldIngots,
    SticksPaintings,
    Saddle,
    CakeStew,
    RottenFlesh,
    NetherStar,
    Bookshelves,
    Pumpkins,
    GoldenApples,
    Buckets,
    Meat,
    Veggies,
    EnderKit,
    RandomPotions,
    SpawnEggs,
    Heads,
    JukeboxDisc,
    Brewing,
    RedstoneKit,
    ColoredBlocks,
    OreKit,
    QuartzKit,
    FishingGear,
    JokeItems,
    Flowers,
    EnchantedBooks,
    Prismarine,
    LuckyAnimal,
    ColoredSheep,
    ExtraDrops,
    XpBottles,
    FlyingTnt,
    LightningCreeper,
    Giant,
    Wither,
    Ghast,
    ElderGuardian,
    KillerRabbit,
    Bob,
    GhostRider,
    StackedPigs,
    Horses,
    Llamas,
    WitchBats,
    BigSlimes,
    PetPack,
    HeroVillager,
    FallingColumn,
    TerracottaPole,
    TntPole,
    BabyArmorStand,
    MonsterApocalypse,
    AnvilCage,
    WaterCage,
    LavaCage,
    LavaPit,
    LuckyFort,
    LuckyTemple,
    WishingWell,
    BouncingCastle,
    GiantLuckyGood,
    GiantLuckyBad,
    Explosion,
    ChoiceOf2,
    HeroSword,
    HeroBow,
    HeroCrossbowTrident,
    HeroTools,
    HeroArmor,
    HeroPotion,
    EvilPotion,
    LuckySword,
    LuckyBow,
    LuckyPotion,
    TrialUpdate,
    SnifferUpdate,
    WildUpdate,
    CaveUpdate,
    NetherUpdate,
    SpringDrop,
    WardenAwakening,
    HeavyCoreTreasure,
    SmithingTemplates,
    LuckyBundle,
}

const OUTCOMES: &[(u32, Event)] = &[
    (8, Event::WoodTools),
    (8, Event::StoneTools),
    (8, Event::GoldTools),
    (9, Event::IronTools),
    (8, Event::DiamondTools),
    (9, Event::LeatherArmor),
    (8, Event::GoldArmor),
    (7, Event::ChainArmor),
    (7, Event::IronArmor),
    (3, Event::DiamondArmor),
    (5, Event::HorseArmor),
    (8, Event::BowArrows),
    (7, Event::Sponge),
    (8, Event::Tnt8),
    (8, Event::Obsidian14),
    (5, Event::EnchTable),
    (5, Event::EndPortalFrames),
    (2, Event::DragonEgg),
    (7, Event::EnderChests),
    (2, Event::Beacon),
    (6, Event::Droppers8),
    (6, Event::Hay8),
    (8, Event::ChestLoot),
    (10, Event::GoldIngots),
    (8, Event::SticksPaintings),
    (4, Event::Saddle),
    (6, Event::CakeStew),
    (6, Event::RottenFlesh),
    (2, Event::NetherStar),
    (6, Event::Bookshelves),
    (7, Event::Pumpkins),
    (6, Event::GoldenApples),
    (6, Event::Buckets),
    (8, Event::Meat),
    (8, Event::Veggies),
    (7, Event::EnderKit),
    (6, Event::RandomPotions),
    (6, Event::SpawnEggs),
    (5, Event::Heads),
    (5, Event::JukeboxDisc),
    (5, Event::Brewing),
    (7, Event::RedstoneKit),
    (7, Event::ColoredBlocks),
    (7, Event::OreKit),
    (5, Event::QuartzKit),
    (6, Event::FishingGear),
    (4, Event::JokeItems),
    (5, Event::Flowers),
    (7, Event::EnchantedBooks),
    (6, Event::Prismarine),
    (7, Event::LuckyAnimal),
    (5, Event::ColoredSheep),
    (6, Event::ExtraDrops),
    (5, Event::XpBottles),
    (5, Event::FlyingTnt),
    (4, Event::LightningCreeper),
    (4, Event::Giant),
    (2, Event::Wither),
    (4, Event::Ghast),
    (4, Event::ElderGuardian),
    (4, Event::KillerRabbit),
    (4, Event::Bob),
    (3, Event::GhostRider),
    (4, Event::StackedPigs),
    (3, Event::Horses),
    (4, Event::Llamas),
    (4, Event::WitchBats),
    (5, Event::BigSlimes),
    (5, Event::PetPack),
    (3, Event::HeroVillager),
    (5, Event::FallingColumn),
    (3, Event::TerracottaPole),
    (3, Event::TntPole),
    (3, Event::BabyArmorStand),
    (3, Event::MonsterApocalypse),
    (4, Event::AnvilCage),
    (4, Event::WaterCage),
    (3, Event::LavaCage),
    (4, Event::LavaPit),
    (2, Event::LuckyFort),
    (1, Event::LuckyTemple),
    (12, Event::WishingWell),
    (3, Event::BouncingCastle),
    (2, Event::GiantLuckyGood),
    (2, Event::GiantLuckyBad),
    (4, Event::Explosion),
    (3, Event::ChoiceOf2),
    (2, Event::HeroSword),
    (2, Event::HeroBow),
    (2, Event::HeroCrossbowTrident),
    (2, Event::HeroTools),
    (2, Event::HeroArmor),
    (2, Event::HeroPotion),
    (3, Event::EvilPotion),
    (2, Event::LuckySword),
    (2, Event::LuckyBow),
    (3, Event::LuckyPotion),
    (4, Event::TrialUpdate),
    (4, Event::SnifferUpdate),
    (4, Event::WildUpdate),
    (4, Event::CaveUpdate),
    (4, Event::NetherUpdate),
    (3, Event::SpringDrop),
    (1, Event::WardenAwakening),
    (4, Event::HeavyCoreTreasure),
    (4, Event::SmithingTemplates),
    (1, Event::LuckyBundle),
];

fn pick_outcome(salt: u64) -> Event {
    let weights: Vec<u32> = OUTCOMES.iter().map(|(w, _)| *w).collect();
    let i = pick(salt, &weights);
    OUTCOMES[i].1
}

fn event_luck_sign(ev: Event) -> i32 {
    use Event::*;
    match ev {
        // 正面事件（幸运值为正时权重提高）
        WoodTools | StoneTools | GoldTools | IronTools | DiamondTools | LeatherArmor | GoldArmor
        | ChainArmor | IronArmor | DiamondArmor | HorseArmor | BowArrows | Sponge | EnchTable
        | EndPortalFrames | DragonEgg | EnderChests | Beacon | Droppers8 | Hay8 | ChestLoot
        | GoldIngots | SticksPaintings | Saddle | CakeStew | NetherStar | Bookshelves | Pumpkins
        | GoldenApples | Buckets | Meat | Veggies | EnderKit | RandomPotions | SpawnEggs | Heads
        | JukeboxDisc | Brewing | RedstoneKit | ColoredBlocks | OreKit | QuartzKit | FishingGear
        | JokeItems | Flowers | EnchantedBooks | Prismarine | LuckyAnimal | ColoredSheep
        | ExtraDrops | XpBottles | Horses | Llamas | PetPack | HeroVillager | HeroSword | HeroBow
        | HeroCrossbowTrident | HeroTools | HeroArmor | HeroPotion | LuckySword | LuckyBow
        | LuckyPotion | LuckyBundle | ChoiceOf2 | WishingWell | BouncingCastle | LuckyFort
        | LuckyTemple | GiantLuckyGood | SnifferUpdate | WildUpdate | CaveUpdate | SpringDrop
        | HeavyCoreTreasure | SmithingTemplates => 1,
        // 负面事件（幸运值为负时权重提高）
        FlyingTnt | LightningCreeper | Giant | Wither | Ghast | KillerRabbit | Bob | GhostRider
        | WitchBats | MonsterApocalypse | AnvilCage | WaterCage | LavaCage | LavaPit | Explosion
        | GiantLuckyBad | EvilPotion | WardenAwakening => -1,
        // 中性事件
        _ => 0,
    }
}

fn pick_outcome_luck(salt: u64, luck: i32) -> Event {
    if luck == 0 {
        return pick_outcome(salt);
    }
    let bias = (luck.clamp(-100, 100) as f64) / 100.0;
    let weights: Vec<u32> = OUTCOMES
        .iter()
        .map(|(w, ev)| {
            let sign = event_luck_sign(*ev);
            if sign > 0 {
                ((*w as f64) * (1.0 + bias)).round().max(1.0) as u32
            } else if sign < 0 {
                ((*w as f64) * (1.0 - bias)).round().max(1.0) as u32
            } else {
                *w
            }
        })
        .collect();
    OUTCOMES[pick(salt, &weights)].1
}

fn spawn_many(host: &mut dyn ServerHost, dim: &str, pos: [i32; 3], kind: &str, count: u32, salt: u64) {
    spawn_ring(host, dim, pos[0] as f64 + 0.5, pos[1] as f64 + 1.0, pos[2] as f64 + 0.5, kind, count, 4.5, salt, "");
}

impl Default for LuckyBlock {
    fn default() -> Self {
        Self
    }
}

impl LuckyBlock {
    fn trigger(&self, host: &mut dyn ServerHost, used: [i32; 3], luck: i32) {
        let player = host.players().acting_player();
        let ppos = player
            .and_then(|p| p.entity().position(host))
            .map(|p| [p[0] as i32, p[1] as i32, p[2] as i32])
            .unwrap_or(used);
        let dim = host.dimension().to_string();
        let salt = (used[0] as i64 as u64).wrapping_mul(31)
            ^ (used[1] as i64 as u64).wrapping_mul(131)
            ^ (used[2] as i64 as u64).wrapping_mul(8191)
            ^ (ppos[0] as i64 as u64)
            ^ (WORLD_TICKS.load(Ordering::Relaxed) << 7);
        let (x, y, z) = (used[0], used[1], used[2]);
        let (cx, cy, cz) = (x as f64 + 0.5, y as f64, z as f64 + 0.5);

        run(host, &dim, &format!("setblock {x} {y} {z} minecraft:air"));
        let ev = pick_outcome_luck(salt, luck);
        if luck != 0 {
            tell_title(host, &dim, "@p", &format!("幸运方块幸运值：{luck:+} 生效"), if luck > 0 { "gold" } else { "red" });
        }
        match ev {
            Event::WoodTools => {
                for t in ["pickaxe", "axe", "shovel", "hoe", "sword"] {
                    give(host, &dim, &format!("minecraft:wooden_{t}"), 1);
                }
            }
            Event::StoneTools => {
                for t in ["pickaxe", "axe", "shovel", "hoe", "sword"] {
                    give(host, &dim, &format!("minecraft:stone_{t}"), 1);
                }
            }
            Event::GoldTools => {
                for t in ["pickaxe", "axe", "shovel", "hoe", "sword"] {
                    give(host, &dim, &format!("minecraft:golden_{t}"), 1);
                }
            }
            Event::IronTools => {
                let tools = ["pickaxe", "axe", "shovel", "hoe", "sword"];
                for _ in 0..range(salt, 2, 3) {
                    give(host, &dim, &format!("minecraft:iron_{}", tools[range(salt ^ 3, 0, 4) as usize]), 1);
                }
            }
            Event::DiamondTools => {
                let tools = ["pickaxe", "axe", "shovel", "hoe", "sword"];
                for _ in 0..range(salt, 1, 2) {
                    give(host, &dim, &format!("minecraft:diamond_{}", tools[range(salt ^ 3, 0, 4) as usize]), 1);
                }
            }
            Event::LeatherArmor => {
                for p in ["helmet", "chestplate", "leggings", "boots"] {
                    give(host, &dim, &format!("minecraft:leather_{p}"), 1);
                }
            }
            Event::GoldArmor => {
                for p in ["helmet", "chestplate", "leggings", "boots"] {
                    give(host, &dim, &format!("minecraft:golden_{p}"), 1);
                }
            }
            Event::ChainArmor => {
                for p in ["helmet", "chestplate", "leggings", "boots"] {
                    give(host, &dim, &format!("minecraft:chainmail_{p}"), 1);
                }
            }
            Event::IronArmor => {
                for p in ["helmet", "chestplate", "leggings", "boots"] {
                    give(host, &dim, &format!("minecraft:iron_{p}"), 1);
                }
            }
            Event::DiamondArmor => {
                for p in ["helmet", "chestplate", "leggings", "boots"] {
                    give(host, &dim, &format!("minecraft:diamond_{p}"), 1);
                }
            }
            Event::HorseArmor => {
                let arms = ["minecraft:leather_horse_armor", "minecraft:iron_horse_armor", "minecraft:golden_horse_armor", "minecraft:diamond_horse_armor"];
                let a = arms[range(salt, 0, 3) as usize];
                give(host, &dim, a, 1);
            }
            Event::BowArrows => {
                give(host, &dim, "minecraft:bow", 1);
                give(host, &dim, "minecraft:arrow", range(salt, 16, 32));
            }
            Event::Sponge => give(host, &dim, "minecraft:sponge", 1),
            Event::Tnt8 => give(host, &dim, "minecraft:tnt", 8),
            Event::Obsidian14 => give(host, &dim, "minecraft:obsidian", 14),
            Event::EnchTable => give(host, &dim, "minecraft:enchanting_table", 1),
            Event::EndPortalFrames => give(host, &dim, "minecraft:end_portal_frame", range(salt, 2, 6)),
            Event::DragonEgg => give(host, &dim, "minecraft:dragon_egg", 1),
            Event::EnderChests => give(host, &dim, "minecraft:ender_chest", 2),
            Event::Beacon => give(host, &dim, "minecraft:beacon", 1),
            Event::Droppers8 => give(host, &dim, "minecraft:dropper", 8),
            Event::Hay8 => give(host, &dim, "minecraft:hay_block", 8),
            Event::ChestLoot => {
                let tables = ["spawn_bonus_chest", "simple_dungeon", "stronghold_corridor", "shipwreck_map"];
                let t = tables[range(salt, 0, 3) as usize];
                let off = range(salt ^ 3, 0, 2) as i32;
                let (cx2, cz2) = (x + off, z + off);
                run(host, &dim, &format!("setblock {cx2} {y} {cz2} minecraft:chest replace"));
                run(host, &dim, &format!("loot insert {cx2} {y} {cz2} loot minecraft:chests/{t}"));
            }
            Event::GoldIngots => give(host, &dim, "minecraft:gold_ingot", range(salt, 4, 12)),
            Event::SticksPaintings => {
                give(host, &dim, "minecraft:stick", range(salt, 8, 20));
                give(host, &dim, "minecraft:painting", range(salt ^ 3, 2, 5));
            }
            Event::Saddle => give(host, &dim, "minecraft:saddle", 1),
            Event::CakeStew => {
                give(host, &dim, "minecraft:cake", 1);
                give(host, &dim, "minecraft:rabbit_stew", range(salt, 2, 5));
            }
            Event::RottenFlesh => give(host, &dim, "minecraft:rotten_flesh", range(salt, 8, 20)),
            Event::NetherStar => give(host, &dim, "minecraft:nether_star", 1),
            Event::Bookshelves => {
                give(host, &dim, "minecraft:bookshelf", range(salt, 4, 8));
                give(host, &dim, "minecraft:book", range(salt ^ 3, 8, 16));
            }
            Event::Pumpkins => {
                give(host, &dim, "minecraft:pumpkin", range(salt, 4, 8));
                give(host, &dim, "minecraft:jack_o_lantern", range(salt ^ 3, 4, 8));
            }
            Event::GoldenApples => {
                give(host, &dim, "minecraft:golden_apple", range(salt, 2, 4));
                give(host, &dim, "minecraft:enchanted_golden_apple", 1);
            }
            Event::Buckets => {
                for b in ["milk_bucket", "water_bucket", "lava_bucket", "powder_snow_bucket"] {
                    give(host, &dim, &format!("minecraft:{b}"), 1);
                }
            }
            Event::Meat => {
                let meat = ["beef", "porkchop", "mutton", "chicken", "rabbit"];
                let m = meat[range(salt, 0, 4) as usize];
                give(host, &dim, &format!("minecraft:cooked_{m}"), range(salt ^ 3, 8, 16));
            }
            Event::Veggies => {
                let veg = ["bread", "baked_potato", "carrot", "apple", "golden_carrot", "melon_slice", "cookie"];
                let v = veg[range(salt, 0, 6) as usize];
                give(host, &dim, &format!("minecraft:{v}"), range(salt ^ 3, 8, 20));
            }
            Event::EnderKit => {
                give(host, &dim, "minecraft:ender_pearl", 10);
                give(host, &dim, "minecraft:ender_eye", 5);
            }
            Event::RandomPotions => {
                let ps = ["night_vision", "leaping", "fire_resistance", "swiftness", "water_breathing", "healing", "regeneration", "strength"];
                let p = ps[range(salt, 0, 7) as usize];
                give_comp(host, &dim, "minecraft:splash_potion", &format!("potion_contents={{potion:\"minecraft:{p}\"}}"), range(salt ^ 3, 4, 8));
            }
            Event::SpawnEggs => {
                let eggs = ["pig_spawn_egg", "cow_spawn_egg", "sheep_spawn_egg", "chicken_spawn_egg", "creeper_spawn_egg", "villager_spawn_egg"];
                let e = eggs[range(salt, 0, 5) as usize];
                give(host, &dim, &format!("minecraft:{e}"), range(salt ^ 3, 4, 8));
            }
            Event::Heads => {
                let heads = ["skeleton_skull", "wither_skeleton_skull", "zombie_head", "creeper_head", "player_head"];
                let h = heads[range(salt, 0, 4) as usize];
                give(host, &dim, &format!("minecraft:{h}"), range(salt ^ 3, 1, 3));
            }
            Event::JukeboxDisc => {
                give(host, &dim, "minecraft:jukebox", 1);
                let discs = ["music_disc_cat", "music_disc_13", "music_disc_blocks", "music_disc_chirp", "music_disc_stal", "music_disc_mellohi"];
                give(host, &dim, &format!("minecraft:{}", discs[range(salt, 0, 5) as usize]), 1);
            }
            Event::Brewing => {
                give(host, &dim, "minecraft:brewing_stand", 1);
                give(host, &dim, "minecraft:blaze_powder", range(salt, 2, 6));
                give(host, &dim, "minecraft:nether_wart", range(salt ^ 3, 4, 8));
            }
            Event::RedstoneKit => {
                for (it, n) in [("redstone", 12), ("repeater", 4), ("comparator", 4), ("piston", 6), ("sticky_piston", 4), ("observer", 4), ("dispenser", 4)] {
                    give(host, &dim, &format!("minecraft:{it}"), n);
                }
            }
            Event::ColoredBlocks => {
                let colors = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "purple", "cyan", "blue", "brown", "green", "red", "black"];
                for c in colors {
                    give(host, &dim, &format!("minecraft:{c}_wool"), 4);
                }
            }
            Event::OreKit => {
                for (it, lo, hi) in [("iron_ingot", 8, 16), ("gold_ingot", 8, 16), ("diamond", 8, 16), ("emerald", 8, 16), ("lapis_lazuli", 8, 16)] {
                    give(host, &dim, &format!("minecraft:{it}"), range(salt + it.len() as u64, lo, hi));
                }
                give(host, &dim, "minecraft:firework_rocket", 20);
            }
            Event::QuartzKit => {
                give(host, &dim, "minecraft:quartz_block", range(salt, 8, 16));
                give(host, &dim, "minecraft:quartz", range(salt ^ 3, 8, 16));
            }
            Event::FishingGear => {
                give(host, &dim, "minecraft:fishing_rod", 1);
                give(host, &dim, "minecraft:cod", range(salt, 4, 10));
                give(host, &dim, "minecraft:salmon", range(salt ^ 3, 2, 6));
            }
            Event::JokeItems => {
                let jokes = [("minecraft:clock", "You're wasting your time"), ("minecraft:compass", "Home is where the heart is"), ("minecraft:stick", "The Stick of Truth")];
                let j = jokes[range(salt, 0, 2) as usize];
                give_comp(host, &dim, j.0, &format!("custom_name=\"{}\"", j.1), 1);
            }
            Event::Flowers => {
                let flowers = ["poppy", "dandelion", "blue_orchid", "allium", "azure_bluet", "red_tulip", "orange_tulip", "white_tulip", "pink_tulip", "oxeye_daisy", "cornflower", "lily_of_the_valley"];
                let f = flowers[range(salt, 0, 11) as usize];
                give(host, &dim, &format!("minecraft:{f}"), 64);
            }
            Event::EnchantedBooks => {
                give(host, &dim, "minecraft:anvil", 1);
                for _ in 0..range(salt, 7, 10) {
                    give(host, &dim, "minecraft:enchanted_book", 1);
                }
            }
            Event::Prismarine => {
                give(host, &dim, "minecraft:prismarine", range(salt, 8, 16));
                give(host, &dim, "minecraft:prismarine_bricks", range(salt ^ 3, 8, 16));
                give(host, &dim, "minecraft:sea_lantern", range(salt ^ 7, 4, 8));
            }
            Event::LuckyAnimal => {
                let animals = [("pig", "Lucky Pig"), ("cow", "Lucky Cow"), ("chicken", "Lucky Chicken"), ("sheep", "Lucky Sheep"), ("rabbit", "Lucky Rabbit"), ("squid", "Unlucky Squid")];
                let a = animals[range(salt, 0, 5) as usize];
                let color = if a.0 == "squid" { "red" } else { "gold" };
                spawn_ring(host, &dim, cx, cy, cz, &format!("minecraft:{}", a.0), 4, 2.5, salt, &format!("CustomName='{{\"text\":\"{}\",\"color\":\"{}\"}}',PersistenceRequired:1b", a.1, color));
            }
            Event::ColoredSheep => {
                let colors = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"];
                for (i, c) in colors.iter().enumerate() {
                    let a = (i as f64 / 16.0) * std::f64::consts::TAU;
                    summon(host, &dim, "minecraft:sheep", cx + a.cos() * 3.5, cy + 0.2, cz + a.sin() * 3.5, &format!("Color:{}b,CustomName='{{\"text\":\"{}\",\"color\":\"{}\"}}'", i, c, c));
                }
            }
            Event::ExtraDrops => {
                give(host, &dim, "minecraft:egg", 40);
                give(host, &dim, "minecraft:diamond", 20);
            }
            Event::XpBottles => {
                give(host, &dim, "minecraft:experience_bottle", range(salt, 16, 32));
            }
            Event::FlyingTnt => {
                for i in 0..6 {
                    let a = frange(salt ^ i, 0.0, std::f64::consts::TAU);
                    let r = frange(salt ^ (i + 7), 0.5, 2.0);
                    summon(host, &dim, "minecraft:tnt", cx, cy + 1.0, cz, &join_nbt(&[&motion(a.cos() * r, 0.9, a.sin() * r), "fuse:80s"]));
                }
            }
            Event::LightningCreeper => {
                summon(host, &dim, "minecraft:creeper", cx + 2.0, cy, cz, "powered:1b");
                summon(host, &dim, "minecraft:lightning_bolt", cx + 2.0, cy, cz, "");
            }
            Event::Giant => {
                summon(host, &dim, "minecraft:zombie", cx + 2.0, cy, cz, "CustomName:'\"巨人僵尸\"',attributes:[{id:'minecraft:scale',base:3.0}]");
            }
            Event::Wither => {
                if range(salt, 0, 9) == 0 {
                    summon(host, &dim, "minecraft:wither", cx + 2.0, cy + 2.0, cz, "");
                    tell(host, &dim, "@p", "凋零出现了！", "red");
                } else {
                    give(host, &dim, "minecraft:nether_star", 1);
                }
            }
            Event::Ghast => {
                if range(salt, 0, 4) == 0 {
                    summon(host, &dim, "minecraft:ghast", cx + 3.0, cy + 5.0, cz, "");
                    tell(host, &dim, "@p", "恶魂出现了！", "red");
                }
            }
            Event::ElderGuardian => {
                if range(salt, 0, 1) == 0 {
                    summon(host, &dim, "minecraft:guardian", cx + 2.0, cy + 1.0, cz, "");
                    summon(host, &dim, "minecraft:guardian", cx - 2.0, cy + 1.0, cz, "");
                    tell(host, &dim, "@p", "守卫者出现了！", "red");
                } else {
                    give(host, &dim, "minecraft:prismarine_shard", 8);
                    give(host, &dim, "minecraft:prismarine_crystals", 4);
                }
            }
            Event::KillerRabbit => {
                summon(host, &dim, "minecraft:rabbit", cx + 1.5, cy, cz, "RabbitType:99b,CustomName='{\"text\":\"The Killer Rabbit of Caerbannog\",\"color\":\"red\"}'");
            }
            Event::Bob => {
                summon(host, &dim, LUCKY_ZOMBIE, cx + 1.5, cy, cz, "CustomName='{\"text\":\"Bob\",\"color\":\"gold\"}',PersistenceRequired:1b,Tags:[\"bob\"],HandItems:[{id:\"minecraft:diamond_sword\",count:1},{id:\"minecraft:air\",count:1}],ArmorItems:[{id:\"minecraft:diamond_boots\",count:1},{id:\"minecraft:diamond_leggings\",count:1},{id:\"minecraft:diamond_chestplate\",count:1},{id:\"minecraft:diamond_helmet\",count:1}]");
                tell(host, &dim, "@p", "身披钻石甲、手持钻石剑的 Bob 出现了！", "red");
            }
            Event::GhostRider => {
                summon(host, &dim, "minecraft:skeleton_horse", cx + 2.0, cy, cz, "Tame:1b,Passengers:[{id:\"minecraft:skeleton\",HandItems:[{id:\"minecraft:bow\",count:1},{id:\"minecraft:air\",count:1}],ArmorItems:[{id:\"minecraft:iron_boots\",count:1},{id:\"minecraft:chainmail_leggings\",count:1},{id:\"minecraft:chainmail_chestplate\",count:1},{id:\"minecraft:chainmail_helmet\",count:1}]}]");
            }
            Event::StackedPigs => {
                for i in 0..5 {
                    summon(host, &dim, "minecraft:pig", cx + 1.0, cy + i as f64 * 0.9, cz, &format!("Passengers:[{}]", if i == 4 { "{id:\"minecraft:villager\",VillagerData:{profession:\"minecraft:nitwit\",level:1}}".to_string() } else { String::new() }));
                }
            }
            Event::Horses => {
                let kinds = ["minecraft:horse", "minecraft:skeleton_horse", "minecraft:zombie_horse"];
                let k = kinds[range(salt, 0, 2) as usize];
                spawn_ring(host, &dim, cx, cy, cz, k, 8, 4.0, salt, "Tame:1b");
            }
            Event::Llamas => {
                for i in 0..8 {
                    let a = (i as f64 / 8.0) * std::f64::consts::TAU;
                    summon(host, &dim, "minecraft:llama", cx + a.cos() * 4.0, cy, cz + a.sin() * 4.0, &format!("Tame:1b,CustomName='{{\"text\":\"Lucky Llama {}\",\"color\":\"gold\"}}'", i + 1));
                }
            }
            Event::WitchBats => {
                summon(host, &dim, "minecraft:witch", cx + 2.0, cy, cz, "");
                spawn_ring(host, &dim, cx, cy + 2.0, cz, "minecraft:bat", 16, 3.0, salt, "");
            }
            Event::BigSlimes => {
                let kind = if range(salt, 0, 1) == 0 { "minecraft:slime" } else { "minecraft:magma_cube" };
                summon(host, &dim, kind, cx + 3.0, cy + 1.0, cz, "Size:10");
            }
            Event::PetPack => {
                let kinds = ["minecraft:wolf", "minecraft:cat", "minecraft:rabbit"];
                let k = kinds[range(salt, 0, 2) as usize];
                spawn_ring(host, &dim, cx, cy, cz, k, range(salt, 4, 8), 3.0, salt, "Tame:1b");
            }
            Event::HeroVillager => {
                let roles = [("hero_weaponsmith", "Hero Weaponsmith", "minecraft:weaponsmith"), ("hero_armorsmith", "Hero Armorsmith", "minecraft:armorsmith"), ("hero_toolsmith", "Hero Toolsmith", "minecraft:toolsmith")];
                let r = roles[range(salt, 0, 2) as usize];
                summon(host, &dim, LUCKY_VILLAGER, cx + 2.0, cy, cz, &format!("CustomName='{{\"text\":\"{}\",\"color\":\"gold\",\"bold\":true}}',PersistenceRequired:1b,Tags:[\"lucky_villager\",\"{}\"],VillagerData:{{profession:\"{}\",level:3}}", r.1, r.0, r.2));
                tell_title(host, &dim, "@p", "英雄村民出现了！和他交易可获得英雄装备", "gold");
            }
            Event::FallingColumn => {
                let mats = [("minecraft:iron_block", 4), ("minecraft:gold_block", 4), ("minecraft:diamond_block", 2), ("minecraft:emerald_block", 2), ("minecraft:lapis_block", 2)];
                let i = pick(salt, &mats.iter().map(|m| m.1).collect::<Vec<_>>());
                let m = mats[i].0;
                run(host, &dim, &format!("fill {x} {y} {z} {x} {} {z} minecraft:air replace", y + 7));
                summon(host, &dim, "minecraft:falling_block", cx, cy + 8.0, cz, &format!("BlockState:{{Name:\"{m}\"}}"));
                if m == "minecraft:diamond_block" {
                    summon(host, &dim, "minecraft:lightning_bolt", cx, cy, cz, "");
                }
            }
            Event::TerracottaPole => {
                run(host, &dim, &format!("fill {x} {y} {z} {x} {} {z} minecraft:air replace", y + 51));
                let colors = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "purple"];
                for i in 0..48i32 {
                    let c = colors[(i as usize / 6) % colors.len()];
                    run(host, &dim, &format!("setblock {x} {} {z} minecraft:{c}_glazed_terracotta replace", y + i));
                }
                run(host, &dim, &format!("setblock {x} {} {z} minecraft:diamond_block replace", y + 48));
                summon(host, &dim, "minecraft:lightning_bolt", cx, cy + 48.0, cz, "");
            }
            Event::TntPole => {
                run(host, &dim, &format!("setblock {x} {} {z} minecraft:redstone_block replace", y - 1));
                for i in 0..4 {
                    run(host, &dim, &format!("setblock {x} {} {z} minecraft:tnt replace", y + i));
                    run(host, &dim, &format!("setblock {} {} {} minecraft:tnt replace", x + 1, y + i, z));
                }
            }
            Event::BabyArmorStand => {
                let colors = ["red", "blue", "green", "yellow", "purple"];
                let c = colors[range(salt, 0, 4) as usize];
                summon(host, &dim, "minecraft:armor_stand", cx + 1.0, cy, cz, &format!("Small:1b,ShowArms:1b,CustomName='{{\"text\":\"Baby #{}\",\"color\":\"{}\"}}',ArmorItems:[{{id:\"minecraft:leather_boots\",count:1,components:{{minecraft:dyed_color:{{\"rgb\":{}}}}}}},{{id:\"minecraft:leather_leggings\",count:1}},{{id:\"minecraft:leather_chestplate\",count:1}},{{id:\"minecraft:leather_helmet\",count:1}}],HandItems:[{{id:\"minecraft:stone_pickaxe\",count:1}},{{id:\"minecraft:air\",count:1}}]", 1, c, range(salt, 0, 0xFFFFFF)));
            }
            Event::MonsterApocalypse => {
                run(host, &dim, "difficulty hard");
                run(host, &dim, "time set 18750");
                run(host, &dim, "effect give @a minecraft:slowness 30 3");
                run(host, &dim, "effect give @a minecraft:blindness 30 0");
                give(host, &dim, "minecraft:wooden_sword", 1);
                for (k, n) in [("minecraft:zombie", 10), ("minecraft:creeper", 5), ("minecraft:spider", 8), ("minecraft:cave_spider", 4), ("minecraft:silverfish", 6), ("minecraft:endermite", 4), ("minecraft:guardian", 4)] {
                    spawn_ring(host, &dim, cx, cy, cz, k, n, 9.0, salt ^ (n as u64 * 13), "");
                }
                tell(host, &dim, "@p", "怪物末日！撑住！", "red");
            }
            Event::AnvilCage => {
                run(host, &dim, "difficulty hard");
                let (px, py, pz) = (ppos[0], ppos[1], ppos[2]);
                for (dx, dz) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                    summon(host, &dim, "minecraft:falling_block", px as f64 + 0.5 + dx as f64, py as f64 + 25.0, pz as f64 + 0.5 + dz as f64, "BlockState:{Name:\"minecraft:anvil\"}");
                }
                tell(host, &dim, "@p", "铁砧从天而降！快跑！", "red");
            }
            Event::WaterCage => {
                let (px, py, pz) = (ppos[0], ppos[1], ppos[2]);
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:obsidian", px - 2, py - 1, pz - 2, px + 2, py + 4, pz + 2));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:air replace", px - 1, py, pz - 1, px + 1, py + 3, pz + 1));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:water replace", px - 1, py, pz - 1, px + 1, py + 3, pz + 1));
                tell(host, &dim, "@p", "黑曜石水牢！", "aqua");
            }
            Event::LavaCage => {
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:stone", x - 2, y, z - 2, x + 2, y + 4, z + 2));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:air replace", x - 1, y, z - 1, x + 1, y + 3, z + 1));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:lava replace", x - 1, y, z - 1, x + 1, y + 3, z + 1));
                tell(host, &dim, "@p", "岩浆笼！", "red");
            }
            Event::LavaPit => {
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:air replace", x - 1, y - 20, z - 1, x + 1, y, z + 1));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:lava replace", x - 1, y - 20, z - 1, x + 1, y - 20, z + 1));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobweb replace", x - 1, y - 19, z - 1, x + 1, y - 19, z + 1));
                tell(host, &dim, "@p", "岩浆深坑！", "red");
            }
            Event::LuckyFort => {
                // 简化版幸运堡垒：石砖小城堡 + 金块装饰 + 宝箱
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:stone_bricks", x - 3, y - 1, z - 3, x + 3, y - 1, z + 3));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:stone_bricks", x - 3, y, z - 3, x - 3, y + 4, z + 3));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:stone_bricks", x + 3, y, z - 3, x + 3, y + 4, z + 3));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:stone_bricks", x - 3, y, z - 3, x + 3, y + 4, z - 3));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:stone_bricks", x - 3, y, z + 3, x + 3, y + 4, z + 3));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:gold_block", x - 3, y + 4, z - 3, x + 3, y + 4, z + 3));
                for dx in [-3, 3] {
                    for dz in [-3, 3] {
                        run(host, &dim, &format!("setblock {} {} {} minecraft:gold_block replace", x + dx, y + 5, z + dz));
                        run(host, &dim, &format!("setblock {} {} {} minecraft:lucky_block:lucky_block replace", x + dx, y + 6, z + dz));
                    }
                }
                run(host, &dim, &format!("setblock {x} {y} {z} minecraft:chest replace"));
                run(host, &dim, &format!("loot insert {x} {y} {z} loot minecraft:chests/simple_dungeon"));
                tell(host, &dim, "@p", "一座幸运堡垒出现了！", "gold");
            }
            Event::LuckyTemple => {
                // 简化版幸运神庙：阶梯金字塔 + 内部幸运方块
                for i in 0..4 {
                    let r = 4 - i;
                    run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:sandstone", x - r, y + i, z - r, x + r, y + i, z + r));
                }
                run(host, &dim, &format!("setblock {x} {} {z} minecraft:lucky_block:lucky_block replace", y + 4));
                for dx in [-3, 3] {
                    for dz in [-3, 3] {
                        run(host, &dim, &format!("setblock {} {} {} minecraft:gold_block replace", x + dx, y + 3, z + dz));
                    }
                }
                tell(host, &dim, "@p", "幸运神庙浮现在眼前！", "gold");
            }
            Event::WishingWell => {
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobblestone", x - 2, y, z - 2, x + 2, y + 1, z + 2));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:water replace", x - 1, y + 1, z - 1, x + 1, y + 1, z + 1));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobblestone", x - 2, y + 2, z - 2, x + 2, y + 2, z - 2));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobblestone", x - 2, y + 2, z + 2, x + 2, y + 2, z + 2));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobblestone", x - 2, y + 2, z - 1, x - 2, y + 2, z + 1));
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:cobblestone", x + 2, y + 2, z - 1, x + 2, y + 2, z + 1));
                give_comp(host, &dim, "minecraft:gold_nugget", "custom_name='{\"text\":\"Coin\",\"italic\":false,\"color\":\"gold\"}'", 1);
                tell(host, &dim, "@p", "许愿井？也许你该丢一枚硬币进去……", "aqua");
            }
            Event::BouncingCastle => {
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:slime_block", x - 4, y - 1, z - 4, x + 4, y - 1, z + 4));
                for dx in [-4, 4] {
                    for dz in [-4, 4] {
                        run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:slime_block", x + dx, y, z + dz, x + dx, y + 4, z + dz));
                    }
                }
                run(host, &dim, &format!("fill {} {} {} {} {} {} minecraft:slime_block", x - 4, y + 4, z - 4, x + 4, y + 4, z + 4));
                tell(host, &dim, "@p", "蹦蹦城堡！", "green");
            }
            Event::GiantLuckyGood => {
                // 5x5x5 巨型幸运方块，敲碎后掉落大量幸运方块
                run(host, &dim, &format!("fill {} {} {} {} {} {} lucky_block:lucky_block replace", x - 1, y, z - 1, x + 1, y + 2, z + 1));
                give(host, &dim, &format!("lucky_block:lucky_block"), 10);
                tell(host, &dim, "@p", "巨型幸运方块！", "gold");
            }
            Event::GiantLuckyBad => {
                run(host, &dim, &format!("fill {} {} {} {} {} {} lucky_block:lucky_block replace", x - 1, y, z - 1, x + 1, y + 2, z + 1));
                tell(host, &dim, "@p", "看起来很倒霉的巨型方块……", "red");
            }
            Event::Explosion => {
                run(host, &dim, "difficulty hard");
                summon(host, &dim, "minecraft:tnt", cx, cy, cz, "fuse:2s");
                tell(host, &dim, "@p", "轰！", "red");
            }
            Event::ChoiceOf2 => {
                run(host, &dim, &format!("setblock {} {} {} lucky_block:lucky_block replace", x - 3, y, z));
                run(host, &dim, &format!("setblock {} {} {} lucky_block:lucky_block replace", x + 3, y, z));
                tell(host, &dim, "@p", "两个幸运方块，选一个吧！", "light_purple");
            }
            Event::HeroSword => {
                give_comp(host, &dim, "minecraft:diamond_sword", "enchantments={levels:{\"minecraft:sharpness\":5,\"minecraft:looting\":3,\"minecraft:fire_aspect\":2,\"minecraft:knockback\":2,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Sword\"", 1);
            }
            Event::HeroBow => {
                give_comp(host, &dim, "minecraft:bow", "enchantments={levels:{\"minecraft:power\":5,\"minecraft:punch\":2,\"minecraft:flame\":1,\"minecraft:infinity\":1,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Bow\"", 1);
            }
            Event::HeroCrossbowTrident => {
                if range(salt, 0, 1) == 0 {
                    give_comp(host, &dim, "minecraft:crossbow", "enchantments={levels:{\"minecraft:quick_charge\":3,\"minecraft:multishot\":1,\"minecraft:piercing\":4,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Crossbow\"", 1);
                } else {
                    give_comp(host, &dim, "minecraft:trident", "enchantments={levels:{\"minecraft:loyalty\":3,\"minecraft:impaling\":5,\"minecraft:channeling\":1,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Trident\"", 1);
                }
            }
            Event::HeroTools => {
                let tools = [("diamond_pickaxe", "Hero's Pickaxe", "efficiency\",\"minecraft:fortune"), ("diamond_axe", "Hero's Axe", "efficiency\",\"minecraft:fortune"), ("diamond_shovel", "Hero's Shovel", "efficiency\",\"minecraft:fortune"), ("diamond_hoe", "Hero's Hoe", "efficiency\",\"minecraft:fortune"), ("fishing_rod", "Hero's Fishing Rod", "lure\",\"minecraft:luck_of_the_sea")];
                let t = tools[range(salt, 0, 4) as usize];
                let comps = match t.0 {
                    "fishing_rod" => format!("enchantments={{levels:{{\"minecraft:{}\":3,\"minecraft:{}\":3,\"minecraft:unbreaking\":3}}}},custom_name=\"Hero's Fishing Rod\"", "lure", "luck_of_the_sea"),
                    _ => format!("enchantments={{levels:{{\"minecraft:efficiency\":5,\"minecraft:fortune\":3,\"minecraft:unbreaking\":3}}}},custom_name=\"{}\"", t.1),
                };
                give_comp(host, &dim, &format!("minecraft:{}", t.0), &comps, 1);
            }
            Event::HeroArmor => {
                let pieces = ["helmet", "chestplate", "leggings", "boots"];
                let p = pieces[range(salt, 0, 3) as usize];
                give_comp(host, &dim, &format!("minecraft:diamond_{p}"), "enchantments={levels:{\"minecraft:protection\":4,\"minecraft:unbreaking\":3,\"minecraft:mending\":1}},custom_name=\"Hero's Armor\"", 1);
            }
            Event::HeroPotion => {
                give_comp(host, &dim, "minecraft:potion", "potion_contents={potion:\"minecraft:fire_resistance\"},custom_name=\"Hero's Potion\"", 1);
            }
            Event::EvilPotion => {
                give_comp(host, &dim, "minecraft:splash_potion", "potion_contents={potion:\"minecraft:harming\"},custom_name=\"Evil Potion\"", 1);
            }
            Event::LuckySword => {
                give(host, &dim, SWORD_ID, 1);
                tell_title(host, &dim, "@p", "稀有！获得幸运剑", "gold");
            }
            Event::LuckyBow => {
                give(host, &dim, BOW_ID, 1);
                tell_title(host, &dim, "@p", "稀有！获得幸运弓", "gold");
            }
            Event::LuckyPotion => {
                let n = range(salt, 10, 15);
                give(host, &dim, POTION_ID, n);
                tell_title(host, &dim, "@p", &format!("获得 {n} 瓶幸运药水"), "light_purple");
            }
            Event::TrialUpdate => {
                run(host, &dim, "difficulty hard");
                summon(host, &dim, "minecraft:breeze", cx + 2.5, cy + 1.0, cz, "");
                summon(host, &dim, "minecraft:bogged", cx - 2.5, cy, cz, "");
                summon(host, &dim, "minecraft:bogged", cx, cy, cz + 2.5, "");
                give(host, &dim, "minecraft:trial_key", 1);
                give(host, &dim, "minecraft:wind_charge", 8);
                give(host, &dim, "minecraft:copper_ingot", 16);
                tell(host, &dim, "@p", "1.21 棘巧试炼：旋风人与沼骸来袭！", "aqua");
            }
            Event::SnifferUpdate => {
                summon(host, &dim, "minecraft:sniffer", cx + 2.5, cy, cz, "");
                summon(host, &dim, "minecraft:camel", cx - 2.5, cy, cz, "");
                give(host, &dim, "minecraft:sniffer_egg", 1);
                give(host, &dim, "minecraft:torchflower_seeds", 4);
                give(host, &dim, "minecraft:pink_petals", 8);
                tell(host, &dim, "@p", "1.20 足迹与故事：嗅探兽和骆驼出现了！", "green");
            }
            Event::WildUpdate => {
                summon(host, &dim, "minecraft:allay", cx + 2.0, cy + 1.0, cz, "");
                summon(host, &dim, "minecraft:allay", cx - 2.0, cy + 1.0, cz, "");
                summon(host, &dim, "minecraft:goat", cx, cy, cz + 2.5, "");
                summon(host, &dim, "minecraft:frog", cx, cy, cz - 2.5, "");
                give(host, &dim, "minecraft:mangrove_propagule", 4);
                give(host, &dim, "minecraft:glow_berries", 8);
                tell(host, &dim, "@p", "1.19 荒野更新：悦灵、山羊与青蛙出现了！", "green");
            }
            Event::CaveUpdate => {
                summon(host, &dim, "minecraft:axolotl", cx + 2.0, cy, cz, "");
                summon(host, &dim, "minecraft:axolotl", cx - 2.0, cy, cz, "");
                summon(host, &dim, "minecraft:glow_squid", cx, cy + 1.0, cz + 2.0, "");
                summon(host, &dim, "minecraft:glow_squid", cx, cy + 1.0, cz - 2.0, "");
                give(host, &dim, "minecraft:amethyst_shard", 24);
                give(host, &dim, "minecraft:glow_ink_sac", 4);
                tell(host, &dim, "@p", "1.17 洞穴与山崖：美西螈和发光鱿鱼出现了！", "aqua");
            }
            Event::NetherUpdate => {
                run(host, &dim, "difficulty hard");
                summon(host, &dim, "minecraft:hoglin", cx + 3.0, cy, cz, "");
                summon(host, &dim, "minecraft:piglin", cx - 3.0, cy, cz, "");
                summon(host, &dim, "minecraft:strider", cx, cy, cz + 3.0, "");
                give(host, &dim, "minecraft:ancient_debris", 2);
                give(host, &dim, "minecraft:gold_ingot", 8);
                tell(host, &dim, "@p", "1.16 下界更新：疣猪兽、猪灵与炽足兽出现了！", "gold");
            }
            Event::SpringDrop => {
                summon(host, &dim, "minecraft:bee", cx + 2.0, cy + 1.0, cz, "");
                summon(host, &dim, "minecraft:bee", cx - 2.0, cy + 1.0, cz, "");
                give(host, &dim, "minecraft:resin_clump", 8);
                give(host, &dim, "minecraft:cactus_flower", 4);
                give(host, &dim, "minecraft:wildflowers", 4);
                give(host, &dim, "minecraft:leaf_litter", 16);
                tell(host, &dim, "@p", "1.21.5 春季小更新：树脂与花朵礼物！", "green");
            }
            Event::WardenAwakening => {
                run(host, &dim, "difficulty hard");
                summon(host, &dim, "minecraft:warden", cx + 2.5, cy, cz, "");
                tell(host, &dim, "@p", "深暗之域震动：监守者被惊醒了！", "red");
            }
            Event::HeavyCoreTreasure => {
                give(host, &dim, "minecraft:heavy_core", 1);
                give(host, &dim, "minecraft:breeze_rod", 2);
                give(host, &dim, "minecraft:wind_charge", 8);
                if range(salt, 0, 3) == 0 {
                    give(host, &dim, "minecraft:mace", 1);
                }
                tell(host, &dim, "@p", "稀有的重锤核心！", "gold");
            }
            Event::SmithingTemplates => {
                let trims = [
                    "minecraft:sentry_armor_trim_smithing_template",
                    "minecraft:dune_armor_trim_smithing_template",
                    "minecraft:coast_armor_trim_smithing_template",
                    "minecraft:wild_armor_trim_smithing_template",
                    "minecraft:ward_armor_trim_smithing_template",
                    "minecraft:eye_armor_trim_smithing_template",
                    "minecraft:vex_armor_trim_smithing_template",
                    "minecraft:tide_armor_trim_smithing_template",
                    "minecraft:snout_armor_trim_smithing_template",
                    "minecraft:rib_armor_trim_smithing_template",
                    "minecraft:spire_armor_trim_smithing_template",
                    "minecraft:wayfinder_armor_trim_smithing_template",
                    "minecraft:shaper_armor_trim_smithing_template",
                    "minecraft:silence_armor_trim_smithing_template",
                    "minecraft:raiser_armor_trim_smithing_template",
                    "minecraft:host_armor_trim_smithing_template",
                    "minecraft:flow_armor_trim_smithing_template",
                    "minecraft:bolt_armor_trim_smithing_template",
                ];
                give(host, &dim, "minecraft:netherite_upgrade_smithing_template", 1);
                let i = range(salt, 0, 17) as usize;
                let j = range(salt ^ 0x55, 0, 17) as usize;
                give(host, &dim, trims[i], 1);
                if j != i {
                    give(host, &dim, trims[j], 1);
                }
                tell(host, &dim, "@p", "发现了稀有的盔甲纹饰与升级模板！", "light_purple");
            }
            Event::LuckyBundle => {
                give(host, &dim, SWORD_ID, 1);
                give(host, &dim, BOW_ID, 1);
                give(host, &dim, POTION_ID, range(salt, 10, 15));
                give(host, &dim, "minecraft:firework_rocket", 20);
                tell_title(host, &dim, "@p", "超级大奖：幸运剑 + 幸运弓 + 幸运药水！", "gold");
            }
        }
        // 官方每个掉落触发时没有固定音效；保留轻微的提示音方便定位
        let _ = spawn_many;
    }
}

impl LuckyBlock {
    fn register_items(&self, registrar: &mut dyn Registrar) {
        let sword = registrar.item_key(SWORD_ID);
        registrar.item_part(sword, LuckySword);
    }
}

#[mod_api::horizon_mod]
impl Hooks for LuckyBlock {
    fn register(&self, registrar: &mut dyn Registrar, _cx: &RegistrationContext) {
        self.register_items(registrar);
    }

    fn use_item_on_block(&self, host: mod_api::HostSide<'_>, event: &mut UseItemOnBlockEvent<'_>) -> Flow {
        // 玩家手持带幸运值的幸运方块对方块使用时，记录即将放置的位置
        if !matches!(event.phase, UsePhase::ItemAfterBlock) {
            return Flow::Continue;
        }
        let mod_api::HostSide::Server(host) = host else { return Flow::Continue };
        let Some(stack) = event.click.stack else { return Flow::Continue };
        if stack.item().id(host) != BLOCK_ID {
            return Flow::Continue;
        }
        let luck = luck_of_stack(stack);
        if luck == 0 {
            return Flow::Continue;
        }
        let face = event.click.hit.face;
        let base = event.click.pos;
        let mut target = [base[0] + face[0], base[1] + face[1], base[2] + face[2]];
        let dim = host.dimension().to_string();
        if !is_air(host, &dim, target) {
            target = base;
        }
        if let Ok(mut list) = PLACED_LUCK.lock() {
            list.retain(|(d, p, _)| !(d == &dim && *p == target));
            list.push((dim, target, luck));
        }
        Flow::Continue
    }

    fn item_crafted(&self, host: &mut dyn ServerHost, event: &mut ItemCraftedEvent<'_>) {
        // 官方 luck_crafting：幸运方块 + 矿物/金苹果等 -> 幸运方块（幸运值累计，范围 -100..100）
        if !event.recipe.starts_with("lucky_block:luck_") {
            return;
        }
        let Some(pref) = host.player(event.player) else { return };
        let Some(dim) = pref.dimension(host).map(|d| d.to_string()) else { return };
        let mut delta = 0i32;
        for input in event.inputs.iter().flatten() {
            let id = input.item().id(host);
            if id == BLOCK_ID {
                delta += luck_of_stack(input);
            } else if let Some((_, v)) = LUCK_MODIFIERS.iter().find(|(k, _)| *k == id.as_str()) {
                delta += *v;
            }
        }
        let new_luck = delta.clamp(-100, 100);
        let mut new_stack = stack_with_luck(event.stack, new_luck);
        if new_luck == 0 {
            new_stack = event.stack.clone();
            let _ = new_stack.apply_components(&{
                let mut p = Compound::new();
                p.insert("!minecraft:custom_data".into(), Tag::Compound(Compound::new()));
                p
            });
        }
        let Some(slots) = pref.inventory_slots(host) else { return };
        // 找到刚合成的幸运方块所在槽位，把其中 1 个替换成带幸运值的那一个
        let Some((slot, stack)) = slots.iter().find(|(_, st)| st.item().id(host) == BLOCK_ID) else { return };
        let slot = *slot;
        if stack.count() <= 1 {
            let _ = pref.set_inventory_slot(host, slot, Some(new_stack));
        } else {
            let mut rest = stack.clone();
            let _ = rest.set_count(stack.count() - 1);
            let _ = pref.set_inventory_slot(host, slot, Some(rest));
            let used: Vec<u32> = slots.iter().map(|(s, _)| *s).collect();
            if let Some(empty) = (0..36u32).find(|s| !used.contains(s)) {
                let _ = pref.set_inventory_slot(host, empty, Some(new_stack));
            } else {
                run(host, &dim, &format!("give @p {BLOCK_ID}[minecraft:custom_data={{lucky_luck:{new_luck}}}] 1"));
            }
        }
        let color = if new_luck > 0 { "gold" } else if new_luck < 0 { "red" } else { "gray" };
        tell_title(host, &dim, "@p", &format!("幸运方块幸运值：{new_luck:+}"), color);
    }

    fn break_block(&self, host: &mut dyn ServerHost, event: &mut BreakBlockEvent<'_>) -> Flow {
        let id = event.state.block().id(host);
        if id != BLOCK_ID {
            return Flow::Continue;
        }
        if host.players().acting_player().is_none() {
            return Flow::Continue;
        }
        let dim = host.dimension().to_string();
        let mut luck = 0;
        if let Ok(mut list) = PLACED_LUCK.lock() {
            if let Some(idx) = list.iter().position(|(d, p, _)| d == &dim && *p == event.pos) {
                luck = list.remove(idx).2;
            }
        }
        DROP_AT.with(|c| c.set(Some([event.pos[0] as f64 + 0.5, event.pos[1] as f64 + 0.5, event.pos[2] as f64 + 0.5])));
        self.trigger(host, event.pos, luck);
        DROP_AT.with(|c| c.set(None));
        event.cancelled = true;
        Flow::Cancel
    }

    fn arrow_loose(&self, host: &mut dyn ServerHost, event: &mut ArrowLooseEvent<'_>) -> Flow {
        if bow_loose(host, event) {
            event.cancelled = true;
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    fn hears_projectile_impacts(&self, _host: &dyn mod_api::Host, event: &mut HearsProjectileImpactsEvent) {
        event.hears = true;
    }

    fn projectile_impact(&self, host: &mut dyn ServerHost, event: &mut ProjectileImpactEvent<'_>) -> Flow {
        bow_impact(host, event)
    }

    fn potion_splash(&self, host: &mut dyn ServerHost, event: &mut PotionSplashEvent<'_>) {
        if event.item == POTION_ID || event.item.ends_with(":lucky_potion") {
            DROP_AT.with(|c| c.set(Some([event.pos[0], event.pos[1] + 0.2, event.pos[2]])));
            potion_trigger(host, event.pos);
            DROP_AT.with(|c| c.set(None));
        }
    }

    fn server_tick(&self, host: &mut dyn ServerHost, _event: &mut ServerTickEvent<'_>) {
        natural_lucky(host);
    }

    fn living_death_post(&self, host: &mut dyn ServerHost, event: &mut LivingDeathPostEvent<'_>) {
        if has_tag(host, event.entity, "bob") {
            let dim = host.dimension().to_string();
            if let Some(pos) = host.entity(event.entity).and_then(|e| e.position(host)) {
                give(host, &dim, SWORD_ID, 1);
                give(host, &dim, "minecraft:diamond", 8);
                if let Some(pos) = Some(pos) {
                    let _ = pos;
                }
            }
        }
    }

    fn trade_with_villager(
        &self,
        host: &mut dyn ServerHost,
        event: &mut TradeWithVillagerEvent<'_>,
    ) {
        if event.kind != LUCKY_VILLAGER && !has_tag(host, event.merchant, "lucky_villager") {
            return;
        }
        // 英雄村民：交易时回赠对应职业的英雄物品
        let dim = host
            .players()
            .acting_player()
            .and_then(|p| p.dimension(host))
            .map(|d| d.to_string())
            .unwrap_or_else(|| host.dimension().to_string());
        if has_tag(host, event.merchant, "hero_weaponsmith") {
            if range(0x7ADE, 0, 1) == 0 {
                give_comp(host, &dim, "minecraft:diamond_sword", "enchantments={levels:{\"minecraft:sharpness\":5,\"minecraft:looting\":3,\"minecraft:fire_aspect\":2,\"minecraft:knockback\":2,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Sword\"", 1);
            } else {
                give_comp(host, &dim, "minecraft:bow", "enchantments={levels:{\"minecraft:power\":5,\"minecraft:punch\":2,\"minecraft:flame\":1,\"minecraft:infinity\":1,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Bow\"", 1);
            }
            tell(host, &dim, "@p", "英雄武器匠交给了你一件英雄武器！", "gold");
            return;
        }
        if has_tag(host, event.merchant, "hero_armorsmith") {
            let pieces = ["helmet", "chestplate", "leggings", "boots"];
            let p = pieces[range(0x7ADF, 0, 3) as usize];
            give_comp(host, &dim, &format!("minecraft:diamond_{p}"), "enchantments={levels:{\"minecraft:protection\":4,\"minecraft:unbreaking\":3,\"minecraft:mending\":1}},custom_name=\"Hero's Armor\"", 1);
            tell(host, &dim, "@p", "英雄盔甲匠交给了你一件英雄盔甲！", "gold");
            return;
        }
        if has_tag(host, event.merchant, "hero_toolsmith") {
            let tools = [("diamond_pickaxe", "Hero's Pickaxe"), ("diamond_axe", "Hero's Axe"), ("diamond_shovel", "Hero's Shovel"), ("fishing_rod", "Hero's Fishing Rod")];
            let t = tools[range(0x7AE0, 0, 3) as usize];
            if t.0 == "fishing_rod" {
                give_comp(host, &dim, "minecraft:fishing_rod", "enchantments={levels:{\"minecraft:lure\":3,\"minecraft:luck_of_the_sea\":3,\"minecraft:unbreaking\":3}},custom_name=\"Hero's Fishing Rod\"", 1);
            } else {
                give_comp(host, &dim, &format!("minecraft:{}", t.0), &format!("enchantments={{levels:{{\"minecraft:efficiency\":5,\"minecraft:fortune\":3,\"minecraft:unbreaking\":3}}}},custom_name=\"{}\"", t.1), 1);
            }
            tell(host, &dim, "@p", "英雄工具匠交给了你一件英雄工具！", "gold");
            return;
        }
        // 普通幸运村民：1/3 回赠礼物
        if range(0x7ADE ^ 0x55, 0, 2) != 0 {
            return;
        }
        let roll = range(0x7ADF ^ 0x55, 0, 4);
        let (item, n, name) = match roll {
            0 => ("minecraft:diamond", range(0x7AE0, 1, 2), "钻石"),
            1 => ("minecraft:emerald", range(0x7AE1, 2, 4), "绿宝石"),
            2 => (POTION_ID, 1, "幸运药水"),
            _ => (BLOCK_ID, 1, "幸运方块"),
        };
        give(host, &dim, item, n);
        tell(host, &dim, "@p", &format!("幸运村民回赠了你：{name} x{n}"), "gold");
    }
}
