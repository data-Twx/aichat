//! Zone de saisie du TUI : curseur mobile, plusieurs lignes et rappel des demandes précédentes.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub struct Saisie {
    texte: String,
    /// Position du curseur, en octets, toujours sur une frontière de caractère.
    curseur: usize,
    historique: Vec<String>,
    /// Demande rappelée, `None` quand on écrit une nouvelle demande.
    rappel: Option<usize>,
    /// Texte en cours d’écriture, rendu quand on redescend en bas de l’historique.
    brouillon: String,
}

impl Saisie {
    pub fn texte(&self) -> &str {
        &self.texte
    }

    pub fn est_vide(&self) -> bool {
        self.texte.is_empty()
    }

    pub fn definir(&mut self, texte: impl Into<String>) {
        self.texte = texte.into();
        self.curseur = self.texte.len();
    }

    pub fn vider(&mut self) {
        self.definir("");
        self.rappel = None;
    }

    /// Retire le texte pour l’envoyer et le garde dans l’historique.
    pub fn prendre(&mut self) -> String {
        let texte = std::mem::take(&mut self.texte);
        self.vider();
        self.memoriser(&texte);
        texte
    }

    pub fn memoriser(&mut self, texte: &str) {
        if !texte.trim().is_empty() && self.historique.last().map(String::as_str) != Some(texte) {
            self.historique.push(texte.to_string());
        }
    }

    /// Insère un texte tapé, collé ou dicté à la position du curseur.
    pub fn inserer(&mut self, texte: &str) {
        let propre: String = texte
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', "    ")
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .collect();
        self.texte.insert_str(self.curseur, &propre);
        self.curseur += propre.len();
    }

    fn precedent(&self) -> usize {
        self.texte[..self.curseur].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn suivant(&self) -> usize {
        self.texte[self.curseur..].chars().next().map_or(self.curseur, |c| self.curseur + c.len_utf8())
    }

    fn mot_precedent(&self) -> usize {
        let avant = self.texte[..self.curseur].trim_end();
        avant.char_indices().rev().find(|(_, c)| c.is_whitespace()).map_or(0, |(i, c)| i + c.len_utf8())
    }

    fn mot_suivant(&self) -> usize {
        let reste = &self.texte[self.curseur..];
        let blancs = reste.len() - reste.trim_start().len();
        reste[blancs..].find(char::is_whitespace).map_or(self.texte.len(), |i| self.curseur + blancs + i)
    }

    fn debut_ligne(&self) -> usize {
        self.texte[..self.curseur].rfind('\n').map_or(0, |i| i + 1)
    }

    fn fin_ligne(&self) -> usize {
        self.texte[self.curseur..].find('\n').map_or(self.texte.len(), |i| self.curseur + i)
    }

    /// Place le curseur à la même colonne sur la ligne qui commence à `debut`.
    fn aller_colonne(&mut self, debut: usize, colonne: usize) {
        let ligne = self.texte[debut..].split('\n').next().unwrap_or("");
        self.curseur = debut + ligne.char_indices().nth(colonne).map_or(ligne.len(), |(i, _)| i);
    }

    fn colonne(&self) -> usize {
        self.texte[self.debut_ligne()..self.curseur].chars().count()
    }

    fn haut(&mut self) {
        let debut = self.debut_ligne();
        if debut > 0 {
            let colonne = self.colonne();
            let precedente = self.texte[..debut - 1].rfind('\n').map_or(0, |i| i + 1);
            return self.aller_colonne(precedente, colonne);
        }
        let cible = match self.rappel {
            Some(0) => return,
            Some(i) => i - 1,
            None if self.historique.is_empty() => return,
            None => {
                self.brouillon = self.texte.clone();
                self.historique.len() - 1
            }
        };
        self.rappel = Some(cible);
        self.definir(self.historique[cible].clone());
    }

    fn bas(&mut self) {
        let fin = self.fin_ligne();
        if fin < self.texte.len() {
            let colonne = self.colonne();
            return self.aller_colonne(fin + 1, colonne);
        }
        let Some(i) = self.rappel else { return };
        if i + 1 < self.historique.len() {
            self.rappel = Some(i + 1);
            self.definir(self.historique[i + 1].clone());
        } else {
            self.rappel = None;
            let brouillon = std::mem::take(&mut self.brouillon);
            self.definir(brouillon);
        }
    }

    /// Traite une touche d’édition ; renvoie faux si elle ne concerne pas la saisie.
    pub fn touche(&mut self, touche: &KeyEvent) -> bool {
        let ctrl = touche.modifiers.contains(KeyModifiers::CONTROL);
        let alt = touche.modifiers.contains(KeyModifiers::ALT);
        // AltGr arrive comme Ctrl+Alt sur certains terminaux : c’est alors un caractère ordinaire.
        let altgr = ctrl && alt;
        match touche.code {
            KeyCode::Enter if alt || touche.modifiers.contains(KeyModifiers::SHIFT) => self.inserer("\n"),
            KeyCode::Char('j') if ctrl && !alt => self.inserer("\n"),
            KeyCode::Char('a') if ctrl && !alt => self.curseur = self.debut_ligne(),
            KeyCode::Char('e') if ctrl && !alt => self.curseur = self.fin_ligne(),
            KeyCode::Char('w') if ctrl && !alt => self.couper(self.mot_precedent(), self.curseur),
            KeyCode::Backspace if alt || ctrl => self.couper(self.mot_precedent(), self.curseur),
            KeyCode::Char('u') if ctrl && !alt => self.couper(self.debut_ligne(), self.curseur),
            KeyCode::Char('k') if ctrl && !alt => self.couper(self.curseur, self.fin_ligne()),
            KeyCode::Char(c) if altgr || (!ctrl && !alt) => self.inserer(c.encode_utf8(&mut [0; 4])),
            KeyCode::Backspace => self.couper(self.precedent(), self.curseur),
            KeyCode::Delete => self.couper(self.curseur, self.suivant()),
            KeyCode::Left if ctrl || alt => self.curseur = self.mot_precedent(),
            KeyCode::Right if ctrl || alt => self.curseur = self.mot_suivant(),
            KeyCode::Left => self.curseur = self.precedent(),
            KeyCode::Right => self.curseur = self.suivant(),
            KeyCode::Home if !self.est_vide() => self.curseur = self.debut_ligne(),
            KeyCode::End if !self.est_vide() => self.curseur = self.fin_ligne(),
            KeyCode::Up if touche.modifiers.is_empty() => self.haut(),
            KeyCode::Down if touche.modifiers.is_empty() => self.bas(),
            _ => return false,
        }
        true
    }

    fn couper(&mut self, debut: usize, fin: usize) {
        self.texte.replace_range(debut..fin, "");
        self.curseur = debut;
    }

    /// Lignes à l’écran pour cette largeur, avec la position (colonne, ligne) du curseur.
    pub fn lignes(&self, largeur: usize) -> (Vec<String>, (usize, usize)) {
        let largeur = largeur.max(2);
        let mut lignes = vec![String::new()];
        let mut colonne = 0;
        let mut curseur = (0, 0);
        for (i, c) in self.texte.char_indices() {
            let taille = c.width().unwrap_or(0);
            if c != '\n' && colonne + taille > largeur {
                lignes.push(String::new());
                colonne = 0;
            }
            if i == self.curseur {
                curseur = (colonne, lignes.len() - 1);
            }
            if c == '\n' {
                lignes.push(String::new());
                colonne = 0;
            } else {
                lignes.last_mut().unwrap().push(c);
                colonne += taille;
            }
        }
        if self.curseur == self.texte.len() {
            if colonne >= largeur {
                lignes.push(String::new());
                colonne = 0;
            }
            curseur = (colonne, lignes.len() - 1);
        }
        (lignes, curseur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn presser(saisie: &mut Saisie, code: KeyCode, modifs: KeyModifiers) -> bool {
        saisie.touche(&KeyEvent::new(code, modifs))
    }

    #[test]
    fn edition_au_milieu_avec_accents() {
        let mut s = Saisie::default();
        s.inserer("été ici");
        for _ in 0..4 {
            presser(&mut s, KeyCode::Left, KeyModifiers::NONE);
        }
        presser(&mut s, KeyCode::Backspace, KeyModifiers::NONE);
        s.inserer("a");
        assert_eq!(s.texte(), "éta ici");
        presser(&mut s, KeyCode::End, KeyModifiers::NONE);
        presser(&mut s, KeyCode::Char('w'), KeyModifiers::CONTROL);
        assert_eq!(s.texte(), "éta ");
    }

    #[test]
    fn rappel_des_demandes_et_retour_au_brouillon() {
        let mut s = Saisie::default();
        for demande in ["une", "deux"] {
            s.inserer(demande);
            s.prendre();
        }
        s.inserer("brouillon");
        presser(&mut s, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(s.texte(), "deux");
        presser(&mut s, KeyCode::Up, KeyModifiers::NONE);
        presser(&mut s, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(s.texte(), "une");
        presser(&mut s, KeyCode::Down, KeyModifiers::NONE);
        presser(&mut s, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(s.texte(), "brouillon");
    }

    #[test]
    fn plusieurs_lignes_curseur_et_decoupe() {
        let mut s = Saisie::default();
        s.inserer("abc\r\nde");
        assert_eq!(s.lignes(10), (vec!["abc".to_string(), "de".to_string()], (2, 1)));
        presser(&mut s, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(s.lignes(10).1, (2, 0));
        s.definir("abcd");
        assert_eq!(s.lignes(2), (vec!["ab".to_string(), "cd".to_string(), String::new()], (0, 2)));
    }

    #[test]
    fn altgr_reste_un_caractere() {
        let mut s = Saisie::default();
        assert!(presser(&mut s, KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT));
        assert_eq!(s.texte(), "@");
        assert!(!presser(&mut s, KeyCode::Char('t'), KeyModifiers::CONTROL));
    }
}
