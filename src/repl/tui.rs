use super::*;

use super::selection;
use crate::utils::IS_STDOUT_TERMINAL;
use inquire::Select;
use unicode_width::UnicodeWidthChar;

use anyhow::Result;
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode,
        KeyEventKind, KeyModifiers, MouseButton, MouseEventKind,
    },
    execute,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame, Terminal,
};
use reedline::Completer;
use std::io::{stdout, Stdout};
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
        Color::DarkGray
    } else if line.starts_with('│') {
        Color::Yellow
    } else if line.starts_with('┌') || line.starts_with('└') {
        Color::DarkGray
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

/// Style de premier plan accentué (respecte NO_COLOR).
fn style_couleur(couleur: Color) -> Style {
    Style::default().fg(accent(couleur))
}

/// Fenêtre encadrée façon OpenCode : bordure arrondie et titre dans la bordure haute.
fn bloc(titre: &str, couleur: Color) -> Block<'static> {
    let style = style_couleur(couleur);
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(style)
        .title(Line::from(Span::styled(format!("─ {titre} "), style)))
}

/// Zone intérieure d’un cadre (sans les bordures).
fn interieur(zone: Rect) -> Rect {
    Rect {
        x: zone.x + 1,
        y: zone.y + 1,
        width: zone.width.saturating_sub(2),
        height: zone.height.saturating_sub(2),
    }
}

/// Espace de remplissage jusqu’à la largeur, pour effacer le reste de la ligne.
fn remplir_ligne(texte: &str, largeur: usize) -> String {
    let texte = truncate(texte, largeur);
    let manque = largeur.saturating_sub(unicode_width::UnicodeWidthStr::width(texte.as_str()));
    format!("{texte}{}", " ".repeat(manque))
}

/// Pour l’accueil (rendu crossterm dédié) : entrer sur l’écran alternatif.
pub(super) fn enter_screen(out: &mut Stdout) -> Result<()> {
    terminal::enable_raw_mode()?;
    if let Err(err) = execute!(
        out,
        EnterAlternateScreen,
        crossterm::cursor::Hide,
        EnableMouseCapture,
        EnableBracketedPaste
    ) {
        let _ = terminal::disable_raw_mode();
        return Err(err.into());
    }
    Ok(())
}

/// Pour l’accueil : quitter l’écran alternatif et rendre le terminal au REPL.
pub(super) fn leave_screen(out: &mut Stdout) -> Result<()> {
    let screen = execute!(
        out,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show,
        crossterm::style::ResetColor
    );
    let raw = terminal::disable_raw_mode();
    screen?;
    raw?;
    Ok(())
}

/// Terminal du TUI, construit sur ratatui (backend crossterm).
struct Tui {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl Tui {
    fn enter() -> Result<Self> {
        if !*IS_STDOUT_TERMINAL {
            bail!("Aucun TTY pour le TUI");
        }
        terminal::enable_raw_mode()?;
        let mut out = stdout();
        if let Err(err) = execute!(
            out,
            EnterAlternateScreen,
            crossterm::cursor::Hide,
            EnableMouseCapture,
            EnableBracketedPaste
        ) {
            let _ = terminal::disable_raw_mode();
            return Err(err.into());
        }
        let mut terminal = Terminal::new(CrosstermBackend::new(out))?;
        terminal.clear()?;
        Ok(Self { terminal })
    }

    /// Rend la main au terminal (invite externe, sortie) ; l’écran alternatif est conservé.
    fn pause(&mut self) -> Result<()> {
        execute!(
            self.terminal.backend_mut(),
            DisableBracketedPaste,
            DisableMouseCapture,
            crossterm::cursor::Show,
            crossterm::style::ResetColor
        )?;
        terminal::disable_raw_mode()?;
        Ok(())
    }

    /// Efface l’écran pour une invite externe (inquire) hors du rendu ratatui.
    fn effacer(&mut self) -> Result<()> {
        execute!(
            self.terminal.backend_mut(),
            Clear(ClearType::All),
            crossterm::cursor::MoveTo(0, 0)
        )?;
        Ok(())
    }

    /// Reprend le plein écran après pause et force un redessin complet.
    fn resume(&mut self) -> Result<()> {
        terminal::enable_raw_mode()?;
        execute!(
            self.terminal.backend_mut(),
            crossterm::cursor::Hide,
            EnableMouseCapture,
            EnableBracketedPaste
        )?;
        self.terminal.clear()?;
        Ok(())
    }

    fn leave(&mut self) -> Result<()> {
        let screen = execute!(
            self.terminal.backend_mut(),
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show,
            crossterm::style::ResetColor
        );
        let raw = terminal::disable_raw_mode();
        screen?;
        raw?;
        Ok(())
    }

    fn draw(
        &mut self,
        config: &GlobalConfig,
        history: &[String],
        input: &str,
        scroll: &mut usize,
        menu: &[(String, String)],
        menu_sel: usize,
    ) -> Result<()> {
        self.terminal.draw(|frame| {
            render(frame, config, history, input, scroll, menu, menu_sel);
        })?;
        Ok(())
    }
}

/// Dessine toute l’interface dans le tampon ratatui (diff minimal, pas de clignotement).
fn render(
    frame: &mut Frame,
    config: &GlobalConfig,
    history: &[String],
    input: &str,
    scroll: &mut usize,
    menu: &[(String, String)],
    menu_sel: usize,
) {
    let zone = frame.area();
    let width = zone.width as usize;
    let height = zone.height as usize;
    if height < 10 || width < 10 {
        frame.render_widget(Paragraph::new("> Terminal trop petit pour le TUI"), zone);
        return;
    }
    let menu_rows = menu.len().min(height.saturating_sub(10));
    let chunks = Layout::vertical([
        Constraint::Length(1), // en-tête
        Constraint::Length(1), // onglets
        Constraint::Min(4),    // corps
        Constraint::Length(menu_rows as u16),
        Constraint::Length(4), // saisie
        Constraint::Length(1), // pied de page
    ])
    .split(zone);
    let (header_area, tabs_area, body_area, menu_area, saisie_area, footer_area) =
        (chunks[0], chunks[1], chunks[2], chunks[3], chunks[4], chunks[5]);

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate(&header_line(config), width),
            style_couleur(Color::Cyan),
        ))),
        header_area,
    );
    let (tabs, saved_sessions) = {
        let cfg = config.read();
        let saved = tui_session_names(config);
        let active = cfg.session.as_ref().map(|session| session.name().to_string());
        let mut tabs = format!("  {} 0 · Sans session ", if active.is_none() { "●" } else { "○" });
        for (index, name) in saved.iter().take(9).enumerate() {
            tabs.push_str(&format!(
                "  {} {} · {} ",
                if active.as_deref() == Some(name.as_str()) { "●" } else { "○" },
                index + 1,
                name
            ));
        }
        (tabs, saved)
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate(&tabs, width),
            style_couleur(Color::Green),
        ))),
        tabs_area,
    );

    let sidebar_width = if width >= 70 { (width / 3).min(32) } else { 0 };
    let panel_width = if width >= 110 { width * 3 / 10 } else { 0 };
    let chat_width = width - sidebar_width - panel_width;
    let colonnes = Layout::horizontal([
        Constraint::Length(sidebar_width as u16),
        Constraint::Length(chat_width as u16),
        Constraint::Length(panel_width as u16),
    ])
    .split(body_area);
    let contenu_rows = (body_area.height as usize).saturating_sub(2);

    if sidebar_width > 0 {
        let mut sidebar = vec!["  DOSSIER COURANT".to_string()];
        sidebar.extend(
            wrap_line(
                &std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
                sidebar_width.saturating_sub(6),
            )
            .into_iter()
            .map(|line| format!("  {line}")),
        );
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
        frame.render_widget(bloc("Projet", Color::DarkGray), colonnes[0]);
        let zone = interieur(colonnes[0]);
        let lignes: Vec<Line> = sidebar
            .iter()
            .take(contenu_rows)
            .map(|line| {
                let section = line.starts_with("  DOSSIER") || line.starts_with("  RAG ") || line.starts_with("  SESSIONS");
                let color = if section {
                    Color::Cyan
                } else if line.contains('●') {
                    Color::Green
                } else {
                    Color::Reset
                };
                Line::from(Span::styled(truncate(line, zone.width as usize), style_couleur(color)))
            })
            .collect();
        frame.render_widget(Paragraph::new(lignes), zone);
    }

    // Chat : défilement borné à la longueur réelle.
    let inner_w = chat_width.saturating_sub(2);
    let mut wrapped: Vec<(String, Color)> = vec![];
    for line in history {
        let color = history_color(line);
        wrapped.extend(
            wrap_line(line, inner_w.saturating_sub(2).max(1))
                .into_iter()
                .map(|part| (format!(" {part}"), color)),
        );
    }
    let max_scroll = wrapped.len().saturating_sub(contenu_rows);
    *scroll = (*scroll).min(max_scroll);
    let end = wrapped.len() - *scroll;
    let start = end.saturating_sub(contenu_rows);
    let titre_chat = if *scroll > 0 {
        format!("Conversation · {} plus bas", scroll)
    } else {
        "Conversation".to_string()
    };
    let mut b = bloc(&titre_chat, Color::DarkGray);
    if *scroll > 0 {
        let indice = format!(" ↑ {} lignes au-dessus · Fin : bas ", start);
        b = b.title_bottom(Line::from(Span::styled(indice, style_couleur(Color::Yellow))));
    }
    frame.render_widget(b, colonnes[1]);
    let zone_chat = interieur(colonnes[1]);
    let lignes_affichees: Vec<String> = wrapped.iter().map(|(line, _)| truncate(line, inner_w)).collect();
    selection::enregistrer_vue(zone_chat, start, lignes_affichees);
    let lignes_chat: Vec<Line> = wrapped[start..end]
        .iter()
        .enumerate()
        .map(|(i, (line, color))| {
            selection::rendre_ligne(start + i, &truncate(line, inner_w), style_couleur(*color))
        })
        .collect();
    frame.render_widget(Paragraph::new(lignes_chat), zone_chat);

    if panel_width > 0 {
        frame.render_widget(bloc("Activité", Color::DarkGray), colonnes[2]);
        let zone = interieur(colonnes[2]);
        let lignes: Vec<Line> = lignes_activite(history)
            .iter()
            .take(contenu_rows)
            .map(|(line, color)| {
                Line::from(Span::styled(
                    truncate(&format!(" {line}"), zone.width as usize),
                    style_couleur(*color),
                ))
            })
            .collect();
        frame.render_widget(Paragraph::new(lignes), zone);
    }

    if menu_rows > 0 {
        let debut = (menu_sel + 1).saturating_sub(menu_rows);
        let lignes: Vec<Line> = menu
            .iter()
            .skip(debut)
            .take(menu_rows)
            .enumerate()
            .map(|(offset, (name, description))| {
                let text = remplir_ligne(&format!("  {name:<14} {description}"), width);
                let style = if debut + offset == menu_sel {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    style_couleur(Color::Cyan)
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        frame.render_widget(Paragraph::new(lignes), menu_area);
    }

    // Saisie sur deux lignes : la première pour écrire, la seconde pour modèle et débit.
    let saisie_x = saisie_area.x as usize;
    let saisie_w = saisie_area.width as usize;
    frame.render_widget(bloc("Saisie", Color::Green), saisie_area);
    let inner = saisie_w.saturating_sub(4).max(1);
    let (texte, couleur) = if input.is_empty() {
        ("› Tapez ou dictez (Hex) · Entrée envoie".to_string(), Color::DarkGray)
    } else {
        (format!("› {input}"), Color::Green)
    };
    let visible = wrap_line(&texte, inner).pop().unwrap_or_default();
    let cursor_x = (saisie_x + 2 + unicode_width::UnicodeWidthStr::width(visible.as_str()))
        .min(saisie_x + saisie_w - 2) as u16;
    let zone_texte = Rect {
        x: (saisie_x + 2) as u16,
        y: saisie_area.y + 1,
        width: inner as u16,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(visible, style_couleur(couleur)))),
        zone_texte,
    );
    let debit = match crate::client::DEBIT_DERNIER.lock().ok().and_then(|d| *d) {
        Some(v) => format!("{v:.1} tok/s (estimé)"),
        None => "— tok/s".to_string(),
    };
    let tour = super::TOUR_EN_COURS.load(std::sync::atomic::Ordering::Relaxed);
    let debit = if tour > 0 {
        format!("{debit}  ·  tour {tour}/40")
    } else {
        debit
    };
    let modele = config.read().current_model().id();
    let zone_infos = Rect {
        x: (saisie_x + 2) as u16,
        y: saisie_area.y + 2,
        width: inner as u16,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate(&format!("{modele}  ·  {debit}"), inner),
            style_couleur(Color::DarkGray),
        ))),
        zone_infos,
    );
    frame.set_cursor_position((cursor_x, saisie_area.y + 1));

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            truncate(
                "  Ctrl+P Commandes  ·  Ctrl+T Session  ·  Alt+0–9 Onglets  ·  PgUp/PgDn Historique  ·  Échap Quitter",
                width,
            ),
            style_couleur(Color::DarkGray),
        ))),
        footer_area,
    );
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

/// Agents parcourus par la touche Tab (saisie vide). `code` s’affiche « build ».
const CYCLE_AGENTS: [&str; 3] = ["code", "plan", "analyst"];

fn nom_affiche_agent(nom: &str) -> &str {
    match nom {
        "code" => "build",
        autre => autre,
    }
}

/// Nombre maximal de lignes de sortie affichées pour une commande `!`.
const SORTIE_COMMANDE_MAX: usize = 40;

/// Lance une commande tapée avec `!` et renvoie les lignes à afficher dans le chat.
fn lignes_commande(commande: &str) -> Vec<String> {
    let resultat = match crate::function::executer_commande(commande) {
        Ok(resultat) => resultat,
        Err(err) => return vec![format!("Erreur : {err:#}")],
    };
    let code = resultat["code"].as_i64().unwrap_or(-1);
    let sortie: Vec<&str> = resultat["sortie"].as_str().unwrap_or("").lines().collect();
    let mut lignes = vec![format!("$ {commande}")];
    if sortie.len() > SORTIE_COMMANDE_MAX {
        lignes.push(format!("  … {} lignes masquées", sortie.len() - SORTIE_COMMANDE_MAX));
    }
    let debut = sortie.len().saturating_sub(SORTIE_COMMANDE_MAX);
    lignes.extend(sortie[debut..].iter().map(|ligne| format!("  {ligne}")));
    lignes.push(format!("→ code {code}"));
    lignes
}

/// Copie la dernière réponse dans le presse-papiers (commande `.copy` du TUI).
fn copier_derniere_reponse(config: &GlobalConfig) -> String {
    let reponse = config
        .read()
        .last_message
        .as_ref()
        .map(|v| v.output.clone())
        .filter(|texte| !texte.is_empty());
    match reponse {
        None => "Aucune réponse à copier.".to_string(),
        Some(texte) => match crate::utils::set_text(&texte) {
            Ok(()) => "✓ Dernière réponse copiée dans le presse-papiers.".to_string(),
            Err(err) => format!("Erreur : {err:#}"),
        },
    }
}

/// Agent qui suit `actuel` dans le cycle ; le premier si aucun agent n’est actif.
fn agent_suivant(actuel: Option<&str>) -> &'static str {
    match actuel.and_then(|nom| CYCLE_AGENTS.iter().position(|candidat| *candidat == nom)) {
        Some(position) => CYCLE_AGENTS[(position + 1) % CYCLE_AGENTS.len()],
        None => CYCLE_AGENTS[0],
    }
}

/// Passe à l’agent suivant du cycle : quitte l’agent actif, puis lance le suivant.
async fn cycle_agent(config: &GlobalConfig, history: &mut Vec<String>, abort_signal: &AbortSignal) {
    let actuel = config.read().agent.as_ref().map(|agent| agent.name().to_string());
    let suivant = agent_suivant(actuel.as_deref());
    if actuel.is_some() {
        if let Err(err) = config.write().exit_agent() {
            history.push(format!("Erreur : {err:#}"));
            return;
        }
    }
    match Config::use_agent(config, suivant, None, abort_signal.clone()).await {
        Ok(()) => history.push(format!("Agent actif : {}", nom_affiche_agent(suivant))),
        Err(err) => history.push(format!("Erreur : {err:#}")),
    }
}

pub async fn run_tui(
    config: &GlobalConfig,
    abort_signal: AbortSignal,
    intro: Vec<String>,
) -> Result<()> {
    let mut tui = Tui::enter()?;
    let mut history: Vec<String> = intro;
    let mut souris_active = true;
    history.extend(seed_history(config));
    let mut input = String::new();
    let mut scroll: usize = 0;
    let mut completer = super::completer::ReplCompleter::new(config);
    let mut menu_sel: usize = 0;
    let mut last_input = String::new();
    let mut menu_closed_for: Option<String> = None;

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
            tui.draw(config, &history, &input, &mut scroll, &menu, menu_sel)?;
            let key = match event::read()? {
                Event::Key(key) => key,
                Event::Mouse(souris) => {
                    match souris.kind {
                        MouseEventKind::ScrollUp => scroll = scroll.saturating_add(3),
                        MouseEventKind::ScrollDown => scroll = scroll.saturating_sub(3),
                        MouseEventKind::Down(MouseButton::Left) => selection::debut(souris.column, souris.row),
                        MouseEventKind::Drag(MouseButton::Left) => selection::glisser(souris.column, souris.row),
                        MouseEventKind::Up(MouseButton::Left) => {
                            if let Some(texte) = selection::terminer() {
                                let nombre = texte.chars().count();
                                match crate::utils::set_text(&texte) {
                                    Ok(()) => history.push(format!("✓ {nombre} caractères copiés.")),
                                    Err(err) => history.push(format!("Erreur : copie impossible ({err:#})")),
                                }
                                // Le message ajouté ne doit pas faire glisser la vue quand on a défilé.
                                if scroll > 0 {
                                    scroll = scroll.saturating_add(1);
                                }
                            }
                        }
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
                    tui.pause()?;
                    tui.effacer()?;
                    let default_name = format!("session-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
                    let chosen = inquire::Text::new("Nom de la nouvelle session :")
                        .with_initial_value(&default_name)
                        .prompt_skippable();
                    tui.resume()?;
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
                    tui.pause()?;
                    tui.effacer()?;
                    let mut commands = available_command_names(config);
                    if commands.contains(&".agent") {
                        commands.push(".agent new");
                    }
                    let choice = Select::new("Commandes AIChat :", commands).prompt_skippable();
                    tui.resume()?;
                    match choice {
                        Ok(Some(command)) => input = command.to_string(),
                        Ok(None) => {}
                        Err(err) => history.push(format!("Erreur : {err}")),
                    }
                }
                KeyCode::Tab if input.is_empty() => {
                    tui.pause()?;
                    cycle_agent(config, &mut history, &abort_signal).await;
                    tui.resume()?;
                }
                KeyCode::Tab if input.starts_with('.') => {
                    if let Some(suggestion) = completer.complete(&input, input.len()).first() {
                        input.replace_range(
                            suggestion.span.start..suggestion.span.end,
                            &suggestion.value,
                        );
                    }
                }
                KeyCode::F(2) => {
                    souris_active = !souris_active;
                    if souris_active {
                        execute!(stdout(), EnableMouseCapture)?;
                        history.push("Molette de souris active (F2 pour sélectionner du texte).".into());
                    } else {
                        execute!(stdout(), DisableMouseCapture)?;
                        history.push(
                            "Sélection de texte active : sélectionnez à la souris puis copiez avec le raccourci du terminal. F2 pour revenir à la molette.".into(),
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
                    if let Some(commande) = line.trim().strip_prefix('!').map(str::trim).filter(|c| !c.is_empty()) {
                        // Commande tapée par l’utilisateur : lancée directement, sans passer par le modèle.
                        history.extend(lignes_commande(commande));
                        scroll = 0;
                        continue;
                    }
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
                        tui.draw(config, &history, &input, &mut scroll, &[], 0)?;
                        tui.pause()?;
                        abort_signal.reset();
                        let result =
                            codefile_generate(config, description, abort_signal.clone()).await;
                        tui.resume()?;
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
                            ".undo" => Some(crate::snapshot::annuler_confirme()),
                            ".todo" => Some(crate::todo::texte()),
                            ".diff" => Some(crate::snapshot::diff_depot()),
                            _ if trimmed == ".check" || trimmed.starts_with(".check ") => {
                                let args = trimmed.strip_prefix(".check").map(str::trim).filter(|v| !v.is_empty());
                                Some(crate::check::texte_commande(args))
                            }
                            ".copy" => Some(copier_derniere_reponse(config)),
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
                        tui.pause()?;
                        tui.effacer()?;
                        abort_signal.reset();
                        let before_session = config
                            .read()
                            .session
                            .as_ref()
                            .map(|session| session.name().to_string());
                        let result = run_repl_command(config, abort_signal.clone(), &line).await;
                        tui.resume()?;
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
                    tui.draw(config, &history, &input, &mut scroll, &[], 0)?;
                    // Écran alternatif conservé pendant la génération : les sorties d’outils
                    // restent hors de l’historique du terminal, puis ratatui redessine tout.
                    tui.pause()?;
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
                                    tui.draw(config, &vue, &input, &mut scroll, &[], 0)?;
                                }
                            }
                        }
                    };
                    crate::utils::SPINNER_MUET.store(false, std::sync::atomic::Ordering::Relaxed);
                    tui.resume()?;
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
    let _ = tui.leave();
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

#[cfg(test)]
mod tests_cycle_agent {
    use super::*;

    #[test]
    fn tab_parcourt_build_plan_analyst_puis_revient_au_debut() {
        assert_eq!(agent_suivant(None), "code");
        assert_eq!(agent_suivant(Some("code")), "plan");
        assert_eq!(agent_suivant(Some("plan")), "analyst");
        assert_eq!(agent_suivant(Some("analyst")), "code");
        assert_eq!(agent_suivant(Some("autre")), "code");
        assert_eq!(nom_affiche_agent("code"), "build");
    }
}

#[cfg(test)]
mod tests_commande_bang {
    use super::*;

    #[test]
    fn commande_bang_affiche_sortie_et_code_de_retour() {
        let lignes = lignes_commande("echo bonjour; exit 3");
        assert_eq!(lignes.first().map(String::as_str), Some("$ echo bonjour; exit 3"));
        assert!(lignes.iter().any(|l| l == "  bonjour"));
        assert_eq!(lignes.last().map(String::as_str), Some("→ code 3"));
    }
}
