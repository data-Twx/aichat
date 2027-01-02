use super::*;

use crate::utils::IS_STDOUT_TERMINAL;
use inquire::Select;
use unicode_width::UnicodeWidthChar;

use anyhow::Result;
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode,
        KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute, queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{
        self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate, EnterAlternateScreen,
        LeaveAlternateScreen,
    },
};
use reedline::Completer;
use std::io::{stdout, Write};
use std::path::{Path, PathBuf};

fn wrap_line(line: &str, width: usize) -> Vec<String> {
    let mut rows = vec![String::new()];
    let mut columns = 0;
    for ch in line.chars().filter(|ch| !ch.is_control()) {
        let size = ch.width().unwrap_or(0);
        if columns + size > width && columns > 0 {
            rows.push(String::new());
            columns = 0;
        }
        rows.last_mut().unwrap().push(ch);
        columns += size;
    }
    rows
}

fn truncate(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    wrap_line(text, width).remove(0)
}

// Une palette limitée reste lisible sur les terminaux à 16 couleurs.
fn accent(color: Color) -> Color {
    if *crate::utils::NO_COLOR {
        Color::Reset
    } else {
        color
    }
}

fn history_color(line: &str) -> Color {
    if line.starts_with("vous>") {
        Color::Cyan
    } else if line.starts_with("aichat>") {
        Color::Green
    } else if line.starts_with("Erreur") {
        Color::Red
    } else if line.starts_with('✓') {
        Color::Green
    } else if line.starts_with("🧠") {
        Color::Magenta
    } else if line.starts_with('▏') {
        Color::DarkGrey
    } else if line.starts_with('│') {
        Color::Yellow
    } else if line.starts_with('┌') || line.starts_with('└') {
        Color::DarkGrey
    } else {
        Color::Reset
    }
}

fn header_line(config: &GlobalConfig) -> String {
    let cfg = config.read();
    let agent = cfg
        .agent
        .as_ref()
        .map(|a| a.name().to_string())
        .unwrap_or_else(|| "-".to_string());
    let session = cfg
        .session
        .as_ref()
        .map(|s| s.name().to_string())
        .unwrap_or_else(|| "-".to_string());
    format!(
        "◆ aichat-code   │   {}   │   .perm {}   │   agent {agent}   │   session {session}",
        cfg.current_model().id(),
        cfg.perm_level()
    )
}

fn tui_session_names(config: &GlobalConfig) -> Vec<String> {
    let cfg = config.read();
    let mut names = cfg.list_sessions();
    if let Some(active) = cfg.session.as_ref().map(|s| s.name().to_string()) {
        if !names.iter().any(|name| name == &active) {
            names.insert(0, active);
        }
    }
    names
}

fn seed_history(config: &GlobalConfig) -> Vec<String> {
    let cfg = config.read();
    if let Some(session) = &cfg.session {
        let mut lines = vec![format!("Session « {} » reprise.", session.name())];
        for (who, text) in session.chat_history() {
            let mut parts = text.lines();
            if let Some(first) = parts.next() {
                lines.push(format!("{who}> {first}"));
                lines.extend(parts.map(str::to_owned));
            }
        }
        return lines;
    }
    drop(cfg);
    let mut lines = vec![
        format!("Bienvenue dans {} — TUI d’agents de développement (inspiré d’OpenCode).", crate::utils::APP_NAME),
        "Tapez votre demande puis Entrée. Échap pour quitter, Ctrl+T nouvelle session, Alt+1..9 onglets.".to_string(),
    ];
    if let Some(last) = config.read().last_message.clone() {
        let reponse = crate::utils::strip_think_tag(&last.output);
        let reponse = reponse.trim_start();
        if !reponse.is_empty() {
            lines.extend(format!("aichat> {reponse}").lines().map(str::to_owned));
        }
    }
    lines
}

async fn switch_session(config: &GlobalConfig, target: Option<&str>) -> Result<Vec<String>> {
    {
        let cfg = config.read();
        let current = cfg.session.as_ref().map(|session| session.name().to_string());
        if current.as_deref() == target {
            return Ok(seed_history(config));
        }
        let has_agent = cfg.agent.is_some();
        drop(cfg);
        if has_agent {
            config.write().exit_agent_session()?;
        } else {
            config.write().exit_session()?;
        }
    }
    if let Some(name) = target {
        config.write().use_session(Some(name))?;
    }
    Ok(seed_history(config))
}

/// Réponse finale mise en forme : le code est encadré, sans les balises ``` brutes.
fn mise_en_forme_reponse(reponse: &str) -> Vec<String> {
    let mut lignes = vec![];
    let mut dans_code = false;
    for ligne in reponse.lines() {
        if ligne.trim_start().starts_with("```") {
            if dans_code {
                lignes.push("└".to_string());
            } else {
                let langue = ligne.trim().trim_start_matches('`');
                lignes.push(format!("┌ code {langue}").trim_end().to_string());
            }
            dans_code = !dans_code;
        } else if dans_code {
            lignes.push(format!("│ {ligne}"));
        } else {
            lignes.push(ligne.to_string());
        }
    }
    lignes
}

/// Ajoute une progression reçue : une ligne terminée rejoint l’historique, un fragment reste en cours.
fn appliquer_progres(history: &mut Vec<String>, live: &mut Option<String>, evt: Progres) {
    match evt {
        Progres::Ligne(ligne) => {
            history.push(ligne);
            *live = None;
        }
        Progres::Partiel(partiel) => *live = Some(partiel),
    }
}

/// Historique affiché, avec le fragment en cours en fin de liste.
fn vue_avec_direct(history: &[String], live: &Option<String>) -> Vec<String> {
    let mut vue = history.to_vec();
    if let Some(partiel) = live {
        vue.extend(partiel.lines().map(str::to_owned));
    }
    vue
}

/// Commandes proposées tant que la saisie commence par un point sans espace.
/// Toute la liste est gardée ; le menu défile pour suivre la sélection.
fn menu_entries(completer: &mut super::completer::ReplCompleter, input: &str) -> Vec<(String, String)> {
    if !input.starts_with('.') || input.contains(char::is_whitespace) {
        return vec![];
    }
    completer
        .complete(input, input.len())
        .into_iter()
        .map(|suggestion| {
            (
                suggestion.value.trim_end().to_string(),
                suggestion.description.unwrap_or_default(),
            )
        })
        .collect()
}

/// Cellule de l’écran : caractère, couleur et style inverse.
#[derive(Clone, PartialEq)]
struct Cellule {
    c: char,
    couleur: Color,
    inverse: bool,
}

/// Écran construit en mémoire ; seules les lignes modifiées sont envoyées au terminal.
#[derive(Clone, PartialEq)]
struct Ecran {
    largeur: usize,
    hauteur: usize,
    cellules: Vec<Cellule>,
}

/// Dernière image envoyée : sert à n’envoyer que les lignes qui changent (pas de clignotement).
static PRECEDENT: std::sync::Mutex<Option<Ecran>> = std::sync::Mutex::new(None);

fn invalider_image() {
    if let Ok(mut precedent) = PRECEDENT.lock() {
        *precedent = None;
    }
}

impl Ecran {
    fn nouveau(largeur: usize, hauteur: usize) -> Self {
        let vide = Cellule { c: ' ', couleur: Color::Reset, inverse: false };
        Self { largeur, hauteur, cellules: vec![vide; largeur * hauteur] }
    }

    fn ecrire(&mut self, x: usize, y: usize, texte: &str, couleur: Color) {
        self.ecrire_style(x, y, texte, couleur, false);
    }

    fn ecrire_style(&mut self, x: usize, y: usize, texte: &str, couleur: Color, inverse: bool) {
        if y >= self.hauteur {
            return;
        }
        let mut colonne = x;
        for ch in texte.chars() {
            let largeur = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
            if largeur == 0 {
                continue;
            }
            if colonne + largeur > self.largeur {
                break;
            }
            let index = y * self.largeur + colonne;
            self.cellules[index] = Cellule { c: ch, couleur, inverse };
            if largeur == 2 && colonne + 1 < self.largeur {
                self.cellules[index + 1] = Cellule { c: '\0', couleur, inverse };
            }
            colonne += largeur;
        }
    }

    /// Envoie au terminal les lignes différentes de l’image précédente (tout l’écran si la taille change).
    fn afficher(&self, out: &mut std::io::Stdout, precedent: Option<&Ecran>) -> Result<()> {
        let complet = precedent.map_or(true, |p| p.largeur != self.largeur || p.hauteur != self.hauteur);
        if complet {
            queue!(out, Clear(ClearType::All))?;
        }
        for y in 0..self.hauteur {
            let ligne = &self.cellules[y * self.largeur..(y + 1) * self.largeur];
            if !complet {
                if let Some(p) = precedent {
                    if &p.cellules[y * self.largeur..(y + 1) * self.largeur] == ligne {
                        continue;
                    }
                }
            }
            queue!(out, MoveTo(0, y as u16))?;
            let mut i = 0;
            while i < ligne.len() {
                let cellule = &ligne[i];
                let mut fin = i;
                let mut texte = String::new();
                while fin < ligne.len() && ligne[fin].couleur == cellule.couleur && ligne[fin].inverse == cellule.inverse {
                    if ligne[fin].c != '\0' {
                        texte.push(ligne[fin].c);
                    }
                    fin += 1;
                }
                queue!(out, SetForegroundColor(accent(cellule.couleur)))?;
                if cellule.inverse {
                    queue!(out, SetAttribute(Attribute::Reverse))?;
                }
                queue!(out, Print(texte), SetAttribute(Attribute::Reset), ResetColor)?;
                i = fin;
            }
        }
        Ok(())
    }
}

/// Espace de remplissage jusqu’à la largeur, pour effacer le reste de la ligne.
fn remplir_ligne(texte: &str, largeur: usize) -> String {
    let texte = truncate(texte, largeur);
    let manque = largeur.saturating_sub(unicode_width::UnicodeWidthStr::width(texte.as_str()));
    format!("{texte}{}", " ".repeat(manque))
}

fn draw(
    out: &mut std::io::Stdout,
    config: &GlobalConfig,
    history: &[String],
    input: &str,
    scroll: &mut usize,
    menu: &[(String, String)],
    menu_sel: usize,
) -> Result<()> {
    let (width, height) = terminal::size()?;
    let width = (width as usize).saturating_sub(1);
    let height = height as usize;
    if height < 10 || width < 10 {
        queue!(out, Clear(ClearType::All), MoveTo(0, 0), Print("> Terminal trop petit pour le TUI"))?;
        out.flush()?;
        invalider_image();
        return Ok(());
    }
    let mut e = Ecran::nouveau(width, height);
    e.ecrire(0, 0, &truncate(&header_line(config), width), Color::Cyan);
    let (tabs, saved_sessions) = {
        let cfg = config.read();
        let saved = tui_session_names(config);
        let active = cfg.session.as_ref().map(|session| session.name().to_string());
        let mut tabs = format!("  {} 0 · Sans session ", if active.is_none() { "●" } else { "○" });
        for (index, name) in saved.iter().take(9).enumerate() {
            tabs.push_str(&format!("  {} {} · {} ", if active.as_deref() == Some(name.as_str()) { "●" } else { "○" }, index + 1, name));
        }
        (tabs, saved)
    };
    e.ecrire(0, 1, &truncate(&tabs, width), Color::Green);
    e.ecrire(0, 2, &"─".repeat(width), Color::DarkGrey);

    let sidebar_width = if width >= 70 { (width / 3).min(32) } else { 0 };
    let panel_width = if width >= 110 { width * 3 / 10 } else { 0 };
    let chat_width = width - sidebar_width - panel_width;
    // Fenêtres : bordure haute à la ligne 2, bordure basse à height-6, contenu entre les deux.
    let (haut, bas) = (2usize, height - 6);
    let (contenu_haut, contenu_rows) = (haut + 1, bas.saturating_sub(haut + 1));
    if sidebar_width > 0 {
        let mut sidebar = vec!["  DOSSIER COURANT".to_string()];
        sidebar.extend(wrap_line(&std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(), sidebar_width.saturating_sub(6)).into_iter().map(|line| format!("  {line}")));
        sidebar.push(String::new());
        sidebar.push("  RAG INSTALLÉS".to_string());
        let rags = Config::list_rags();
        let active_rag = config.read().rag.as_ref().map(|rag| rag.name().to_string());
        if rags.is_empty() {
            sidebar.push("  Aucun RAG".to_string());
        } else {
            for rag in &rags {
                let marker = if active_rag.as_deref() == Some(rag.as_str()) { "● " } else { "  " };
                sidebar.push(format!("{marker}{rag}"));
            }
        }
        sidebar.push(String::new());
        sidebar.push("  SESSIONS · Alt+numéro".to_string());
        if saved_sessions.is_empty() {
            sidebar.push("  Aucune session".to_string());
        } else {
            let active_session = config.read().session.as_ref().map(|session| session.name().to_string());
            for (index, name) in saved_sessions.iter().enumerate() {
                let marker = if active_session.as_deref() == Some(name.as_str()) { "●" } else { " " };
                sidebar.push(format!("{} {}. {}", marker, index + 1, name));
            }
        }
        cadre(&mut e, 0, haut, sidebar_width, bas - haut + 1, "Projet", Color::DarkGrey);
        for (row, line) in sidebar.iter().take(contenu_rows).enumerate() {
            let section = line.starts_with("  DOSSIER") || line.starts_with("  RAG ") || line.starts_with("  SESSIONS");
            let color = if section { Color::Cyan } else if line.contains('●') { Color::Green } else { Color::Reset };
            e.ecrire(1, contenu_haut + row, &truncate(line, sidebar_width.saturating_sub(3)), color);
        }
    }

    // Chat : lignes encadrées, défilement borné à la longueur réelle.
    let chat_x = sidebar_width;
    let inner_w = chat_width.saturating_sub(2);
    let mut wrapped: Vec<(String, Color)> = vec![];
    for line in history {
        let color = history_color(line);
        wrapped.extend(wrap_line(line, inner_w.saturating_sub(2).max(1)).into_iter().map(|part| (format!(" {part}"), color)));
    }
    let max_scroll = wrapped.len().saturating_sub(contenu_rows);
    *scroll = (*scroll).min(max_scroll);
    let end = wrapped.len() - *scroll;
    let start = end.saturating_sub(contenu_rows);
    let titre_chat = if *scroll > 0 { format!("Conversation · {} plus bas", scroll) } else { "Conversation".to_string() };
    cadre(&mut e, chat_x, haut, chat_width, bas - haut + 1, &titre_chat, Color::DarkGrey);
    for (row, (line, color)) in wrapped[start..end].iter().enumerate() {
        e.ecrire(chat_x + 1, contenu_haut + row, &truncate(line, inner_w), *color);
    }
    if *scroll > 0 {
        let indice = format!(" ↑ {} lignes au-dessus · Fin : bas ", start);
        e.ecrire(chat_x + 2, bas, &truncate(&indice, inner_w.saturating_sub(2)), Color::Yellow);
    }

    if panel_width > 0 {
        let x = width - panel_width;
        cadre(&mut e, x, haut, panel_width, bas - haut + 1, "Activité", Color::DarkGrey);
        for (row, (line, color)) in lignes_activite(history).iter().take(contenu_rows).enumerate() {
            e.ecrire(x + 1, contenu_haut + row, &truncate(&format!(" {line}"), panel_width.saturating_sub(3)), *color);
        }
    }

    let menu_rows = menu.len().min(height.saturating_sub(10));
    let debut = (menu_sel + 1).saturating_sub(menu_rows);
    for (offset, (name, description)) in menu.iter().skip(debut).take(menu_rows).enumerate() {
        let row = height - 6 - menu_rows + offset;
        let text = remplir_ligne(&format!("  {name:<14} {description}"), width);
        e.ecrire_style(0, row, &text, if debut + offset == menu_sel { Color::Reset } else { Color::Cyan }, debut + offset == menu_sel);
    }

    // Saisie sur deux lignes : la première pour écrire, la seconde pour modèle et débit.
    let (saisie_x, saisie_w) = (sidebar_width, chat_width);
    cadre(&mut e, saisie_x, height - 5, saisie_w, 4, "Saisie", Color::Green);
    let inner = saisie_w.saturating_sub(4).max(1);
    let (texte, couleur) = if input.is_empty() {
        ("› Tapez ou dictez (Hex) · Entrée envoie".to_string(), Color::DarkGrey)
    } else {
        (format!("› {input}"), Color::Green)
    };
    let visible = wrap_line(&texte, inner).pop().unwrap_or_default();
    e.ecrire(saisie_x + 2, height - 4, &visible, couleur);
    let cursor_x = (saisie_x + 2 + unicode_width::UnicodeWidthStr::width(visible.as_str())).min(saisie_x + saisie_w - 2) as u16;
    let debit = match crate::client::DEBIT_DERNIER.lock().ok().and_then(|d| *d) {
        Some(v) => format!("{v:.1} tok/s (estimé)"),
        None => "— tok/s".to_string(),
    };
    let modele = config.read().current_model().id();
    e.ecrire(saisie_x + 2, height - 3, &truncate(&format!("{modele}  ·  {debit}"), inner), Color::DarkGrey);
    e.ecrire(0, height - 1, &truncate("  Ctrl+P Commandes  ·  Ctrl+T Session  ·  Alt+0–9 Onglets  ·  PgUp/PgDn Historique  ·  Échap Quitter", width), Color::DarkGrey);

    // Envoi d’un bloc : seules les lignes modifiées, curseur replacé dans la saisie.
    queue!(out, BeginSynchronizedUpdate)?;
    if let Ok(mut precedent) = PRECEDENT.lock() {
        e.afficher(out, precedent.as_ref())?;
        *precedent = Some(e);
    }
    queue!(out, MoveTo(cursor_x, (height - 4) as u16), Show, EndSynchronizedUpdate)?;
    out.flush()?;
    Ok(())
}

/// Fenêtre à bordure arrondie (╭╮╰╯) avec un titre dans la bordure haute.
fn cadre(e: &mut Ecran, x: usize, y: usize, w: usize, h: usize, titre: &str, couleur: Color) {
    if w < 4 || h < 3 {
        return;
    }
    let interieur = w - 2;
    let entete = truncate(&format!("─ {titre} "), interieur);
    let reste = interieur.saturating_sub(unicode_width::UnicodeWidthStr::width(entete.as_str()));
    e.ecrire(x, y, &format!("╭{entete}{}╮", "─".repeat(reste)), couleur);
    for row in 1..h - 1 {
        e.ecrire(x, y + row, "│", couleur);
        e.ecrire(x + w - 1, y + row, "│", couleur);
    }
    e.ecrire(x, y + h - 1, &format!("╰{}╯", "─".repeat(interieur)), couleur);
}

/// Nombre de lignes d’une page pour PgUp/PgDn, selon la hauteur du terminal.
fn page_defilement() -> usize {
    let (_, hauteur) = terminal::size().unwrap_or((80, 24));
    (hauteur as usize).saturating_sub(8).max(3)
}

/// Contenu du panneau d’activité, relu depuis l’historique : tour, outils récents, fichiers modifiés.
fn lignes_activite(history: &[String]) -> Vec<(String, Color)> {
    let mut lignes = vec![("ACTIVITÉ".to_string(), Color::Cyan)];
    if let Some(tour) = history.iter().rev().find(|line| line.starts_with("⏳")) {
        lignes.push((tour.trim_start_matches("⏳ ").to_string(), Color::Yellow));
    }
    lignes.push((String::new(), Color::Reset));
    lignes.push(("Outils récents".to_string(), Color::Cyan));
    let outils: Vec<&String> = history.iter().filter(|line| line.contains(" ⚙ ")).collect();
    for line in outils.iter().rev().take(8).rev() {
        let texte = line.split_once("] ").map(|(_, reste)| reste).unwrap_or(line);
        let couleur = if texte.contains('✗') { Color::Red } else { Color::Reset };
        lignes.push((texte.to_string(), couleur));
    }
    lignes.push((String::new(), Color::Reset));
    lignes.push(("Fichiers modifiés".to_string(), Color::Cyan));
    let fichiers: Vec<&String> = history.iter().filter(|line| line.starts_with("✓ Fichier")).collect();
    for line in fichiers.iter().rev().take(5).rev() {
        lignes.push((line.to_string(), Color::Green));
    }
    lignes
}

fn clear_for_prompt(out: &mut std::io::Stdout) -> Result<()> {
    invalider_image();
    execute!(out, Clear(ClearType::All), MoveTo(0, 0), ResetColor)?;
    out.flush()?;
    Ok(())
}

pub(super) fn enter_screen(out: &mut std::io::Stdout) -> Result<()> {
    invalider_image();
    terminal::enable_raw_mode()?;
    if let Err(err) = execute!(out, EnterAlternateScreen, Hide, EnableMouseCapture, EnableBracketedPaste) {
        let _ = terminal::disable_raw_mode();
        return Err(err.into());
    }
    Ok(())
}

pub(super) fn leave_screen(out: &mut std::io::Stdout) -> Result<()> {
    invalider_image();
    let screen = execute!(out, DisableBracketedPaste, DisableMouseCapture, LeaveAlternateScreen, Show, ResetColor);
    let raw = terminal::disable_raw_mode();
    screen?;
    raw?;
    Ok(())
}

async fn switch_by_digit(config: &GlobalConfig, digit: char, history: &mut Vec<String>, scroll: &mut usize) {
    let target = if digit == '0' {
        None
    } else {
        tui_session_names(config).get((digit as usize) - ('1' as usize)).cloned()
    };
    if digit == '0' || target.is_some() {
        match switch_session(config, target.as_deref()).await {
            Ok(seeded) => {
                *history = seeded;
                *scroll = 0;
            }
            Err(err) => history.push(format!("Erreur : {err:#}")),
        }
    } else {
        history.push("Onglet introuvable : vérifiez le numéro dans la barre d’onglets.".into());
    }
}

pub async fn run_tui(
    config: &GlobalConfig,
    abort_signal: AbortSignal,
    intro: Vec<String>,
) -> Result<()> {
    if !*IS_STDOUT_TERMINAL {
        bail!("Aucun TTY pour le TUI");
    }
    let mut out = stdout();
    let mut history: Vec<String> = intro;
    history.extend(seed_history(config));
    let mut input = String::new();
    let mut scroll: usize = 0;
    let mut completer = super::completer::ReplCompleter::new(config);
    let mut menu_sel: usize = 0;
    let mut last_input = String::new();
    let mut menu_closed_for: Option<String> = None;

    enter_screen(&mut out)?;
    let result: Result<()> = async {
        loop {
            if last_input != input {
                menu_sel = 0;
                last_input = input.clone();
            }
            let menu = if menu_closed_for.as_deref() == Some(input.as_str()) {
                vec![]
            } else {
                menu_entries(&mut completer, &input)
            };
            if menu_sel >= menu.len() {
                menu_sel = 0;
            }
            draw(&mut out, config, &history, &input, &mut scroll, &menu, menu_sel)?;
            let key = match event::read()? {
                Event::Key(key) => key,
                Event::Mouse(souris) => {
                    match souris.kind {
                        MouseEventKind::ScrollUp => scroll = scroll.saturating_add(3),
                        MouseEventKind::ScrollDown => scroll = scroll.saturating_sub(3),
                        _ => {}
                    }
                    continue;
                }
                // Texte collé ou dicté (Hex) : inséré dans la saisie, sans l’envoyer.
                Event::Paste(texte) => {
                    input.push_str(&texte.replace(['\r', '\n'], " "));
                    scroll = 0;
                    continue;
                }
                _ => continue,
            };
            if key.kind == KeyEventKind::Release {
                continue;
            }
            if !menu.is_empty() {
                match key.code {
                    KeyCode::Up => {
                        menu_sel = (menu_sel + menu.len() - 1) % menu.len();
                        continue;
                    }
                    KeyCode::Down => {
                        menu_sel = (menu_sel + 1) % menu.len();
                        continue;
                    }
                    KeyCode::Tab => {
                        input = format!("{} ", menu[menu_sel].0);
                        continue;
                    }
                    KeyCode::Esc => {
                        menu_closed_for = Some(input.clone());
                        continue;
                    }
                    KeyCode::Enter => {
                        input = menu[menu_sel].0.clone();
                    }
                    _ => {}
                }
            }
            match key.code {
                KeyCode::Esc => {
                    // Alt+chiffre peut arriver en deux événements (Échap puis chiffre).
                    let mut alt_digit: Option<char> = None;
                    if event::poll(std::time::Duration::from_millis(300)).unwrap_or(false) {
                        if let Event::Key(next) = event::read()? {
                            if let KeyCode::Char(digit @ '0'..='9') = next.code {
                                alt_digit = Some(digit);
                            }
                        }
                    }
                    match alt_digit {
                        Some(digit) => {
                            switch_by_digit(config, digit, &mut history, &mut scroll).await;
                        }
                        None => break,
                    }
                }
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.clear();
                }
                KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    clear_for_prompt(&mut out)?;
                    execute!(out, DisableBracketedPaste, DisableMouseCapture)?;
                    terminal::disable_raw_mode()?;
                    let default_name = format!("session-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
                    let chosen = inquire::Text::new("Nom de la nouvelle session :")
                        .with_initial_value(&default_name)
                        .prompt_skippable();
                    terminal::enable_raw_mode()?;
                    execute!(out, EnableMouseCapture, EnableBracketedPaste)?;
                    match chosen {
                        Ok(Some(name)) if !name.trim().is_empty() => {
                            match switch_session(config, Some(name.trim())).await {
                                Ok(seeded) => { history = seeded; scroll = 0; }
                                Err(err) => history.push(format!("Erreur : {err:#}")),
                            }
                        }
                        Ok(_) => {}
                        Err(err) => history.push(format!("Erreur : {err}")),
                    }
                }
                KeyCode::Char(digit @ '0'..='9') if key.modifiers.contains(KeyModifiers::ALT) => {
                    switch_by_digit(config, digit, &mut history, &mut scroll).await;
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    clear_for_prompt(&mut out)?;
                    execute!(out, DisableBracketedPaste, DisableMouseCapture)?;
                    terminal::disable_raw_mode()?;
                    let mut commands = available_command_names(config);
                    if commands.contains(&".agent") {
                        commands.push(".agent new");
                    }
                    let choice = Select::new("Commandes AIChat :", commands).prompt_skippable();
                    terminal::enable_raw_mode()?;
                    execute!(out, EnableMouseCapture, EnableBracketedPaste)?;
                    match choice {
                        Ok(Some(command)) => input = command.to_string(),
                        Ok(None) => {}
                        Err(err) => history.push(format!("Erreur : {err}")),
                    }
                }
                KeyCode::Tab if input.starts_with('.') => {
                    if let Some(suggestion) = completer.complete(&input, input.len()).first() {
                        input.replace_range(
                            suggestion.span.start..suggestion.span.end,
                            &suggestion.value,
                        );
                    }
                }
                KeyCode::PageUp => {
                    scroll = scroll.saturating_add(page_defilement());
                }
                KeyCode::PageDown => {
                    scroll = scroll.saturating_sub(page_defilement());
                }
                KeyCode::Up => {
                    scroll = scroll.saturating_add(3);
                }
                KeyCode::Down => {
                    scroll = scroll.saturating_sub(3);
                }
                KeyCode::Home => {
                    scroll = usize::MAX / 2;
                }
                KeyCode::End => {
                    scroll = 0;
                }
                KeyCode::Backspace => {
                    scroll = 0;
                    input.pop();
                }
                KeyCode::Enter => {
                    if input.trim().is_empty() {
                        continue;
                    }
                    scroll = 0;
                    let line = std::mem::take(&mut input);
                    let line = match line.trim() {
                        "help" | "/help" => ".help".to_string(),
                        "outils" | "/tools" => ".tools".to_string(),
                        _ => line,
                    };
                    history.push(format!("vous> {line}"));
                    if let Some((path, infer)) = requested_directory(&line) {
                        match change_directory(path, infer) {
                            Ok(path) => {
                                history.push(format!("Dossier courant : {}", path.display()))
                            }
                            Err(err) => history.push(format!("Erreur : {err}")),
                        }
                        continue;
                    }
                    if let Some((".codefile", Some(description))) = parse_command(&line) {
                        history.push("Génération des fichiers… Ctrl+C pour interrompre.".into());
                        draw(&mut out, config, &history, &input, &mut scroll, &[], 0)?;
                        execute!(out, DisableBracketedPaste, DisableMouseCapture)?;
                        terminal::disable_raw_mode()?;
                        abort_signal.reset();
                        let result =
                            codefile_generate(config, description, abort_signal.clone()).await;
                        terminal::enable_raw_mode()?;
                        execute!(out, EnableMouseCapture, EnableBracketedPaste)?;
                        history.pop();
                        match result {
                            Ok(report) => history.extend(report.lines().map(str::to_owned)),
                            Err(err) => history.push(format!("Erreur : {err:#}")),
                        }
                        continue;
                    }
                    if line.trim_start().starts_with('.') {
                        // Commande REPL : .help/.perm/.info s’affichent dans l’historique du TUI,
                        // les autres (sélecteurs, .model…) s’exécutent hors plein écran.
                        let trimmed = line.trim();
                        let captured: Option<String> = match trimmed {
                            ".tui" => {
                                Some("Vous êtes déjà dans le TUI. Échap revient au REPL.".into())
                            }
                            ".help" => {
                                let text = super::dump_repl_help_text(config);
                                let (width, height) = terminal::size()?;
                                let rows = text
                                    .lines()
                                    .map(|line| {
                                        wrap_line(line, width.saturating_sub(1) as usize).len()
                                    })
                                    .sum::<usize>();
                                history.extend(text.lines().map(str::to_owned));
                                scroll = rows.saturating_sub(height.saturating_sub(4) as usize);
                                continue;
                            }
                            ".tools" => Some(super::tools_help(config)),
                            ".models" => Some(super::models_text(config)),
                            _ if trimmed == ".model" || trimmed.starts_with(".model ") => {
                                // Dans le TUI, pas de sélecteur hors écran : liste et changement restent ici.
                                let nom = trimmed.strip_prefix(".model").map(str::trim).filter(|v| !v.is_empty());
                                if nom.is_none() {
                                    // Sans argument : la fenêtre est effacée, puis la liste s'affiche seule.
                                    let texte = format!(
                                        "Modèles (● actif) — tapez .model <nom> pour changer\n{}",
                                        super::models_text(config)
                                    );
                                    history.clear();
                                    history.extend(texte.lines().map(str::to_owned));
                                    scroll = 0;
                                    continue;
                                }
                                Some(match nom {
                                    None => String::new(),
                                    Some(nom) => match config.write().set_model(nom) {
                                        Ok(()) => format!("Modèle actif : {}", config.read().current_model().id()),
                                        Err(err) => format!("Erreur : {err:#}"),
                                    },
                                })
                            }
                            _ if trimmed == ".mcp" || trimmed.starts_with(".mcp ") => {
                                let args = trimmed.strip_prefix(".mcp").map(str::trim).filter(|v| !v.is_empty());
                                Some(match crate::mcp::texte_commande(args) {
                                    Ok(texte) => texte,
                                    Err(err) => format!("Erreur : {err:#}"),
                                })
                            }
                            ".perm" => Some(config.read().perm_info()),
                            ".info" => config.read().sysinfo().ok(),
                            ".info session" => config.read().session_info().ok(),
                            ".info rag" => config.read().rag_info().ok(),
                            ".info agent" => config.read().agent_info().ok(),
                            _ => None,
                        };
                        if let Some(text) = captured {
                            for text_line in text.lines() {
                                history.push(text_line.to_string());
                            }
                            continue;
                        }
                        clear_for_prompt(&mut out)?;
                        execute!(out, DisableBracketedPaste, DisableMouseCapture)?;
                        terminal::disable_raw_mode()?;
                        abort_signal.reset();
                        let before_session = config
                            .read()
                            .session
                            .as_ref()
                            .map(|session| session.name().to_string());
                        let result = run_repl_command(config, abort_signal.clone(), &line).await;
                        terminal::enable_raw_mode()?;
                        execute!(out, EnableMouseCapture, EnableBracketedPaste)?;
                        match result {
                            Ok(true) => break,
                            Ok(false) => {
                                let after_session = config
                                    .read()
                                    .session
                                    .as_ref()
                                    .map(|session| session.name().to_string());
                                if after_session != before_session {
                                    history = seed_history(config);
                                    scroll = 0;
                                }
                            }
                            Err(err) => history.push(format!("Erreur : {err}")),
                        }
                        continue;
                    }
                    let marque = history.len();
                    history.push("Génération… Ctrl+C pour interrompre.".into());
                    draw(&mut out, config, &history, &input, &mut scroll, &[], 0)?;
                    // Garder l’écran alternatif : les sorties des outils ne
                    // doivent pas se retrouver dans l’historique du terminal.
                    execute!(out, DisableBracketedPaste, DisableMouseCapture)?;
                    terminal::disable_raw_mode()?;
                    abort_signal.reset();
                    let input_obj = Input::from_str(config, &line, None);
                    let streamed = input_obj.stream();
                    let (progres_tx, mut progres_rx) = tokio::sync::mpsc::unbounded_channel::<Progres>();
                    crate::utils::SPINNER_MUET.store(true, std::sync::atomic::Ordering::Relaxed);
                    let mut live: Option<String> = None;
                    let result = {
                        let appel = super::ask_avec_progres(config, abort_signal.clone(), input_obj, true, false, Some(progres_tx));
                        tokio::pin!(appel);
                        loop {
                            tokio::select! {
                                res = &mut appel => break res,
                                Some(evt) = progres_rx.recv() => {
                                    appliquer_progres(&mut history, &mut live, evt);
                                    while let Ok(suite) = progres_rx.try_recv() {
                                        appliquer_progres(&mut history, &mut live, suite);
                                    }
                                    let vue = vue_avec_direct(&history, &live);
                                    draw(&mut out, config, &vue, &input, &mut scroll, &[], 0)?;
                                }
                            }
                        }
                    };
                    crate::utils::SPINNER_MUET.store(false, std::sync::atomic::Ordering::Relaxed);
                    terminal::enable_raw_mode()?;
                    execute!(out, EnableMouseCapture, EnableBracketedPaste)?;
                    history.remove(marque);
                    while let Ok(suite) = progres_rx.try_recv() {
                        appliquer_progres(&mut history, &mut live, suite);
                    }
                    match result {
                        Ok(_) if streamed => {}
                        Ok(_) => {
                            if let Some(last) = config.read().last_message.clone() {
                                let reponse = crate::utils::strip_think_tag(&last.output);
                                let reponse = reponse.trim_start();
                                if !reponse.is_empty() {
                                    let mut lignes = mise_en_forme_reponse(reponse);
                                    if let Some(premiere) = lignes.first_mut() {
                                        *premiere = format!("aichat> {premiere}");
                                    }
                                    history.extend(lignes);
                                }
                            }
                        }
                        Err(err) => history.push(format!("Erreur : {err}")),
                    }
                }
                KeyCode::Char(ch) => {
                    scroll = 0;
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT)
                    {
                        input.push(ch);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    .await;
    let _ = leave_screen(&mut out);
    result
}

fn requested_directory(line: &str) -> Option<(&str, bool)> {
    if let Some((".cd", args)) = parse_command(line) {
        return Some((args.unwrap_or_default(), false));
    }
    [
        "passe dans le répertoire ",
        "passe dans le repertoire ",
        "va dans le dossier ",
    ]
    .into_iter()
    .find_map(|prefix| line.trim().strip_prefix(prefix))
    .map(|path| {
        (
            path.strip_prefix("de la ")
                .or_else(|| path.strip_prefix("du "))
                .unwrap_or(path),
            true,
        )
    })
}

pub(super) fn change_directory(value: &str, infer: bool) -> Result<PathBuf> {
    let value = value.trim().trim_matches(['"', '\'', '`']);
    if value.is_empty() {
        bail!("Utilisation : .cd <chemin>");
    }
    let mut path = PathBuf::from(crate::utils::resolve_home_dir(value));
    if infer && !path.exists() && Path::new(value).components().count() == 1 {
        let mut matches = std::fs::read_dir(".")?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_name().to_string_lossy().starts_with(value) && entry.path().is_dir()
            });
        if let Some(entry) = matches.next() {
            if matches.next().is_some() {
                bail!("Plusieurs dossiers correspondent. Indiquez le chemin exact avec .cd.");
            }
            path = entry.path();
        }
    }
    std::env::set_current_dir(&path)
        .with_context(|| format!("Impossible d’ouvrir '{}'", path.display()))?;
    Ok(std::env::current_dir()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_respects_terminal_width_and_filters_controls() {
        assert_eq!(truncate("bonjour", 0), "");
        assert_eq!(truncate("été", 2), "ét");
        assert_eq!(wrap_line("ab界c", 4), vec!["ab界", "c"]);
        assert_eq!(wrap_line("a\u{1b}b", 10), vec!["ab"]);
    }

    #[test]
    fn answer_code_blocks_are_framed() {
        let lignes = mise_en_forme_reponse("Voici :\n```rust\nfn main() {}\n```\nFin");
        assert_eq!(lignes, vec!["Voici :", "┌ code rust", "│ fn main() {}", "└", "Fin"]);
    }

    #[test]
    fn activity_panel_shows_turn_tools_and_modified_files() {
        let history = vec![
            "vous> corrige".to_string(),
            "⏳ Réflexion… (tour 2/40)".to_string(),
            "[1/40 · /tmp/p] ⚙ fs_read a.rs → 3 caractères".to_string(),
            "[2/40 · /tmp/p] ⚙ cmd_run cargo test → code 1".to_string(),
            "✓ Fichier modifié : a.rs".to_string(),
        ];
        let lignes = lignes_activite(&history);
        assert!(lignes.iter().any(|(l, _)| l == "Réflexion… (tour 2/40)"));
        assert!(lignes.iter().any(|(l, _)| l == "⚙ cmd_run cargo test → code 1"));
        assert!(lignes.iter().any(|(l, _)| l == "✓ Fichier modifié : a.rs"));
        assert!(!lignes.iter().any(|(l, _)| l.starts_with("vous>")));
    }

    #[test]
    fn conversation_colors_distinguish_speakers_and_errors() {
        assert_eq!(history_color("vous> Bonjour"), Color::Cyan);
        assert_eq!(history_color("aichat> Bonjour"), Color::Green);
        assert_eq!(history_color("Erreur : test"), Color::Red);
        assert_eq!(history_color("texte ordinaire"), Color::Reset);
    }
}
