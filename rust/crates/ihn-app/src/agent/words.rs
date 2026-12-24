//! What is understood without the model: "yes", "a bit lower" and "rub it all out" work at once, always and for free.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Order {
    Yes,
    No,
    /// Units of the page, to the right and down.
    Move(f64, f64),
    /// Its writing on the notebook, on the file beside it, or both.
    Clear { page: bool, file: bool },
}

const YES: &[&str] = &["si", "yes", "vale", "ok", "okay", "okey", "claro", "escribelo", "escribela", "escribe", "hazlo", "dale", "adelante", "ponlo", "ponla", "perfecto", "sure", "yeah", "yep", "write", "ja", "oui"];
const NO: &[&str] = &["no", "nope", "cancela", "cancelalo", "cancel", "dejalo", "borralo", "quitalo", "nein", "non", "descartalo"];
const FILL: &[&str] = &["por", "favor", "please", "ahi", "asi", "esta", "bien", "it", "do", "that", "go", "ahead", "gracias", "thanks", "thank", "you", "lo", "que", "mejor", "muy", "genial", "venga", "bueno", "pues", "y", "a", "the", "there", "aqui", "eso", "is", "fine", "good"];
const WHERE: &[(&str, f64, f64)] = &[("arriba", 0.0, -1.0), ("sube", 0.0, -1.0), ("subelo", 0.0, -1.0), ("up", 0.0, -1.0), ("higher", 0.0, -1.0), ("abajo", 0.0, 1.0), ("baja", 0.0, 1.0), ("bajalo", 0.0, 1.0), ("down", 0.0, 1.0), ("lower", 0.0, 1.0), ("izquierda", -1.0, 0.0), ("left", -1.0, 0.0), ("derecha", 1.0, 0.0), ("right", 1.0, 0.0)];
const HOW: &[&str] = &["mas", "un", "la", "hacia", "para", "muevelo", "mueve", "ponlo", "move", "to", "bit", "more", "further", "poco", "poquito", "pelin", "little", "slightly", "mucho", "bastante", "much", "lot", "of", "todavia", "aun"];
const CLEAR: &[&str] = &["borra", "borralo", "borrala", "borrar", "borres", "quita", "quitalo", "quitar", "limpia", "limpialo", "limpiar", "elimina", "eliminalo", "clear", "erase", "delete", "remove", "wipe"];
const WHAT: &[&str] = &["todo", "has", "escrito", "el", "los", "las", "pantalla", "texto", "textos", "tu", "tus", "de", "all", "everything", "screen", "text", "this", "your", "writing", "notes", "notas", "letra", "escritura", "me", "puedes", "can", "dibujo", "dibujos", "en", "tienes", "hay", "on", "from", "have", "esto", "ya", "lo", "la", "off"];
const FILE: &[&str] = &["pdf", "archivo", "file", "documento", "abierto", "lado", "del", "al", "beside"];

fn plain(words: &str) -> Vec<String> {
    let fold = |c: char| match c {
        'á' | 'à' | 'â' => 'a', 'é' | 'è' | 'ê' => 'e', 'í' | 'ì' => 'i', 'ó' | 'ò' => 'o', 'ú' | 'ü' | 'ù' => 'u', 'ñ' => 'n', c => c,
    };
    words.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.chars().map(fold).collect()).collect()
}

/// `waiting`: it has asked them something. Every word has to belong to the order: any other sentence is for the model.
pub fn order(words: &str, waiting: bool) -> Option<Order> {
    let all = plain(words);
    let has = |list: &[&str]| all.iter().any(|w| list.contains(&w.as_str()));
    let only = |lists: &[&[&str]]| all.iter().all(|w| lists.iter().any(|l| l.contains(&w.as_str())));
    if all.is_empty() || all.len() > 14 {
        return None;
    }
    if waiting {
        if has(NO) && only(&[NO, FILL]) {
            return Some(Order::No);
        }
        let to: Vec<(f64, f64)> = all.iter().filter_map(|w| WHERE.iter().find(|d| d.0 == w)).map(|d| (d.1, d.2)).collect();
        if !to.is_empty() && all.iter().all(|w| [HOW, FILL].iter().any(|l| l.contains(&w.as_str())) || WHERE.iter().any(|d| d.0 == w)) {
            let far = if has(&["poco", "poquito", "pelin", "little", "slightly", "bit"]) { 22.0 } else if has(&["mucho", "bastante", "much", "lot"]) { 130.0 } else { 50.0 };
            let (x, y) = to.iter().fold((0.0f64, 0.0f64), |a, d| (a.0 + d.0, a.1 + d.1));
            return Some(Order::Move(x.clamp(-1.0, 1.0) * far, y.clamp(-1.0, 1.0) * far));
        }
        if has(YES) && only(&[YES, FILL]) {
            return Some(Order::Yes);
        }
    }
    // "Borra el pdf" is not about its writing; "borra lo que has escrito en el pdf" is.
    let file = has(&["pdf", "archivo", "file"]);
    let own = has(&["todo", "texto", "textos", "escrito", "notas", "notes", "text", "writing", "all", "everything", "letra", "dibujos", "lo", "escritura"]) || has(&["borralo", "limpia", "limpialo", "clear"]);
    if has(CLEAR) && only(&[CLEAR, WHAT, FILE, FILL]) && (own || all.len() == 1 || has(&["pantalla", "screen", "esto", "this"])) && !(has(&["documento"]) && !file) {
        return Some(Order::Clear { page: !file, file: true });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_are_told_from_talk() {
        for w in ["Sí", "sí, por favor", "Vale, escríbelo ahí", "yes", "OK"] {
            assert_eq!(order(w, true), Some(Order::Yes), "{w}");
            assert_eq!(order(w, false), None, "{w}");
        }
        for w in ["No", "no, déjalo", "cancel"] {
            assert_eq!(order(w, true), Some(Order::No), "{w}");
        }
        assert_eq!(order("un poco más arriba", true), Some(Order::Move(0.0, -22.0)));
        assert_eq!(order("Más abajo y a la derecha", true), Some(Order::Move(50.0, 50.0)));
        assert_eq!(order("ponlo mucho más a la izquierda, por favor", true), Some(Order::Move(-130.0, 0.0)));
        for w in ["ponlo debajo del título", "sí pero en rojo", "no entiendo el ejercicio", "arriba pone que x vale 3", "¿está bien?"] {
            assert_eq!(order(w, true), None, "{w}");
        }
        for w in ["Borra todo", "bórralo", "borra el texto de la pantalla", "limpia la pantalla", "clear", "erase everything please", "bórrame", "borra lo que has escrito"] {
            let expected = if w == "bórrame" { None } else { Some(Order::Clear { page: true, file: true }) };
            assert_eq!(order(w, false), expected, "{w}");
        }
        assert_eq!(order("borra lo que has escrito en el pdf", false), Some(Order::Clear { page: false, file: true }));
        for w in ["borra el pdf", "borra lo que he escrito yo", "borra la segunda línea", "borra el documento", "cómo se borra una página"] {
            assert_eq!(order(w, false), None, "{w}");
        }
    }
}
