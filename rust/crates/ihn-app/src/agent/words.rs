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
const WHERE: &[(&str, f64, f64)] = &[("arriba", 0.0, -1.0), ("sube", 0.0, -1.0), ("subelo", 0.0, -1.0), ("up", 0.0, -1.0), ("higher", 0.0, -1.0), ("abajo", 0.0, 1.0), ("baja", 0.0, 1.0), ("bajalo", 0.0, 1.0), ("down", 0.0, 1.0), ("lower", 0.0, 1.0), ("izquierda", -1.0, 0.0), ("left", -1.0, 0.0), ("derecha", 1.0, 0.0), ("right", 1.0, 0.0), ("bajar", 0.0, 1.0), ("subir", 0.0, -1.0), ("subela", 0.0, -1.0), ("bajala", 0.0, 1.0), ("avanza", 0.0, 1.0), ("retrocede", 0.0, -1.0)];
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

// ---- what they want done ----------------------------------------------------------------------------------------

/// What is done at once, without the model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Deed {
    /// Units of the page.
    Move(f64, f64),
    Scale(f64),
    /// Degrees, clockwise.
    Turn(f64),
    Thick(f64),
    Color(&'static str),
    Copy,
    Delete,
    Release,
    Undo,
    Redo,
    /// Parts of what is seen, to the right and down.
    Scroll(f64, f64),
    /// Pages from this one.
    Step(i32),
    /// A page by its number; 0 is the last one.
    Page(u32),
    Zoom(f64),
    Tool(&'static str),
    Pen(&'static str),
    /// The same once more.
    Again,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deeds {
    pub list: Vec<Deed>,
    /// In the file beside the notebook, in the notebook; `None`: they did not say.
    pub file: Option<bool>,
}

pub const COLORS: &[(&str, &str)] = &[
    ("rojo", "#E81010"), ("roja", "#E81010"), ("red", "#E81010"), ("azul", "#002FD9"), ("blue", "#002FD9"), ("negro", "#4D4D4D"), ("negra", "#4D4D4D"), ("black", "#4D4D4D"),
    ("verde", "#1E8E3E"), ("green", "#1E8E3E"), ("naranja", "#F57C00"), ("orange", "#F57C00"), ("amarillo", "#F2B705"), ("amarilla", "#F2B705"), ("yellow", "#F2B705"),
    ("morado", "#7B2CBF"), ("morada", "#7B2CBF"), ("violeta", "#7B2CBF"), ("lila", "#7B2CBF"), ("purple", "#7B2CBF"), ("rosa", "#E83E8C"), ("pink", "#E83E8C"),
    ("marron", "#7A4A21"), ("brown", "#7A4A21"), ("gris", "#8A8A8A"), ("gray", "#8A8A8A"), ("grey", "#8A8A8A"), ("celeste", "#3BA7F0"), ("turquesa", "#0FA3A3"),
];
const NUMBERS: &[&str] = &["cero", "uno", "dos", "tres", "cuatro", "cinco", "seis", "siete", "ocho", "nueve", "diez", "once", "doce", "trece", "catorce", "quince"];
/// Units of the page in a unit of theirs.
const UNITS: &[(&str, f64)] = &[("cm", 37.8), ("centimetro", 37.8), ("centimetros", 37.8), ("mm", 3.78), ("milimetro", 3.78), ("milimetros", 3.78), ("cuadro", 18.9), ("cuadros", 18.9), ("cuadrado", 18.9), ("cuadrados", 18.9), ("cuadradito", 18.9), ("cuadraditos", 18.9), ("linea", 24.0), ("lineas", 24.0)];
const LITTLE: &[&str] = &["poco", "poquito", "pelin", "poquitin", "little", "slightly", "bit"];
const LOTS: &[&str] = &["mucho", "bastante", "much", "lot", "muchisimo"];
const GLUE: &[&str] = &["por", "favor", "please", "un", "una", "mas", "more", "a", "al", "el", "la", "lo", "los", "las", "de", "del", "y", "and", "the", "it", "to", "hacia", "para", "en", "in", "on", "of", "ahora", "now", "luego", "then", "me", "pon", "ponme", "hazlo", "hazla", "haz", "hazme", "make", "change", "cambia", "cambialo", "cambiale", "cambiame", "cambiar", "color", "colour", "tinta", "seleccion", "seleccionado", "selection", "esto", "eso", "this", "that", "muy", "ok", "vale", "venga", "puedes", "can", "you", "quiero", "usa", "use", "usar", "coge", "dame", "elige", "selecciona", "con", "tamano", "size", "todavia", "aun", "grados", "degrees", "documento", "document", "que", "tengo", "abierto", "donde", "otro", "su", "se", "vez", "todo"];
const OBJECT: &[&str] = &["muevelo", "muevela", "muevelos", "mueve", "mover", "moverlo", "move", "ponlo", "ponla", "ponlos", "subelo", "subela", "bajalo", "bajala", "desplazalo", "llevalo", "llevala"];
const GOES: &[&str] = &["baja", "bajar", "sube", "subir", "scroll", "scrollea", "ve", "vete", "vamos", "ir", "go", "desplaza", "desplazate", "avanza", "avanzar", "retrocede", "retroceder", "vuelve", "pasa", "pasar", "muevete", "salta"];
const PAGES: &[&str] = &["pagina", "paginas", "page", "pages", "hoja"];
const NEXT: &[&str] = &["siguiente", "proxima", "next", "avanza", "avanzar"];
const BEFORE: &[&str] = &["anterior", "previa", "previous", "atras", "back", "retrocede", "retroceder"];
const FIRST: &[&str] = &["principio", "inicio", "primera", "first", "start", "beginning", "comienzo"];
const LAST: &[&str] = &["final", "ultima", "last", "end"];
const BIG: &[&str] = &["grande", "grandes", "agranda", "agrandalo", "agrandala", "aumenta", "aumentalo", "amplia", "amplialo", "bigger", "larger"];
const SMALL: &[&str] = &["pequeno", "pequena", "pequenos", "chico", "achica", "achicalo", "reduce", "reducelo", "encoge", "encogelo", "smaller"];
const THICK: &[&str] = &["grueso", "gruesa", "gruesos", "engorda", "thicker"];
const THIN: &[&str] = &["fino", "fina", "finos", "delgado", "delgada", "thinner"];
const COPY: &[&str] = &["duplica", "duplicalo", "duplicala", "copia", "copialo", "copiala", "duplicate", "copy"];
const DROP: &[&str] = &["borra", "borralo", "borrala", "borralos", "borralas", "borrar", "elimina", "eliminalo", "eliminala", "eliminar", "quita", "quitalo", "quitala", "delete", "remove", "erase"];
const TURN: &[&str] = &["gira", "giralo", "girala", "girar", "rota", "rotalo", "rotala", "rotar", "rotate"];
const RELEASE: &[&str] = &["suelta", "sueltalo", "deselecciona", "deseleccionalo", "deseleccionar", "listo", "deselect", "done"];
const UNDO: &[&str] = &["deshaz", "deshazlo", "deshacer", "undo"];
const REDO: &[&str] = &["rehaz", "rehazlo", "rehacer", "redo"];
const NEARER: &[&str] = &["acerca", "acercate", "acercar", "zoom"];
const FARTHER: &[&str] = &["aleja", "alejate", "alejar", "out"];
const PEN: &[&str] = &["boli", "boligrafo", "lapiz", "pluma", "pen", "pencil"];
const TOOLS: &[(&str, &str)] = &[("subrayador", "highlighter"), ("marcador", "highlighter"), ("fluorescente", "highlighter"), ("highlighter", "highlighter"), ("goma", "eraser"), ("borrador", "eraser"), ("eraser", "eraser"), ("lazo", "lasso"), ("lasso", "lasso")];
const BESIDE: &[&str] = &["pdf", "archivo", "file", "lado"];
const BOOK: &[&str] = &["libreta", "cuaderno", "notebook", "escribo", "mi"];
const OVER: &[&str] = &["doble", "mitad", "triple", "double", "half", "twice", "otra", "sigue", "again"];

/// `selected`: something is selected. As with [`order`], one word that is not known leaves the sentence to the model.
#[inline(never)]
pub fn deeds(words: &str, selected: bool) -> Option<Deeds> {
    let all = plain(words);
    let has = |list: &[&str]| all.iter().any(|w| list.contains(&w.as_str()));
    let number = all.iter().find_map(|w| w.parse::<f64>().ok().or_else(|| NUMBERS.iter().position(|n| n == w).map(|n| n as f64))).filter(|n| *n < 10_000.0);
    let unit = all.iter().find_map(|w| UNITS.iter().find(|u| u.0 == w)).map(|u| u.1);
    let color = all.iter().find_map(|w| COLORS.iter().find(|c| c.0 == w)).map(|c| c.1);
    let tool = all.iter().find_map(|w| TOOLS.iter().find(|c| c.0 == w)).map(|c| c.1);
    let lists = [LITTLE, LOTS, GLUE, OBJECT, GOES, PAGES, NEXT, BEFORE, FIRST, LAST, BIG, SMALL, THICK, THIN, COPY, DROP, TURN, RELEASE, UNDO, REDO, NEARER, FARTHER, PEN, BESIDE, BOOK, OVER, NUMBERS];
    let known = |w: &String| lists.iter().any(|l| l.contains(&w.as_str())) || w.parse::<f64>().is_ok() || WHERE.iter().any(|d| d.0 == w) || UNITS.iter().any(|d| d.0 == w) || COLORS.iter().any(|d| d.0 == w) || TOOLS.iter().any(|d| d.0 == w);
    if all.is_empty() || all.len() > 18 || !all.iter().all(known) {
        return None;
    }
    let file = if has(BESIDE) { Some(true) } else if has(BOOK) { Some(false) } else { None };
    let one = |d: Deed| Some(Deeds { list: vec![d], file });
    if has(UNDO) {
        return one(Deed::Undo);
    }
    if has(REDO) {
        return one(Deed::Redo);
    }
    if all.len() <= 4 && (has(&["sigue", "again"]) || has(&["otra"]) && has(&["vez"]) || all.last().is_some_and(|w| w == "mas" || w == "more") && all.iter().all(|w| ["un", "mas", "more", "y"].contains(&w.as_str()) || LITTLE.contains(&w.as_str()))) {
        return one(Deed::Again);
    }
    let (little, lots) = (has(LITTLE), has(LOTS));
    let much = |a: f64, b: f64, c: f64| if little { a } else if lots { c } else { b };
    let (x, y) = all.iter().filter_map(|w| WHERE.iter().find(|d| d.0 == w)).fold((0.0f64, 0.0f64), |a, d| (a.0 + d.1, a.1 + d.2));
    let (x, y) = (x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
    let (aims, held) = ((x, y) != (0.0, 0.0), has(OBJECT));
    let goes = !held && (has(GOES) || has(PAGES) || file.is_some() || has(NEARER) || has(FARTHER));
    let mut list = Vec::new();
    if selected && !goes {
        if has(TURN) {
            let by = number.unwrap_or(much(10.0, 90.0, 90.0));
            list.push(Deed::Turn(if x < 0.0 { -by } else { by }));
        } else if aims {
            let far = match (number, unit) {
                (Some(n), Some(u)) => n * u,
                (None, Some(u)) => u,
                (Some(_), None) => return None,
                _ => much(19.0, 57.0, 150.0),
            };
            list.push(Deed::Move(x * far, y * far));
        }
        let times = if has(&["doble", "double", "twice"]) { Some(2.0) } else if has(&["triple"]) { Some(3.0) } else if has(&["mitad", "half"]) { Some(0.5) } else { None };
        if has(SMALL) {
            list.push(Deed::Scale(times.map_or(much(0.87, 0.72, 0.5), |t: f64| if t > 1.0 { 1.0 / t } else { t })));
        } else if has(BIG) || times.is_some() {
            list.push(Deed::Scale(times.unwrap_or(much(1.15, 1.4, 2.0))));
        }
        if has(THICK) || has(THIN) {
            list.push(Deed::Thick(if has(THICK) { much(1.25, 1.6, 2.4) } else { much(0.8, 0.62, 0.4) }));
        }
        list.extend(color.map(Deed::Color));
        if has(COPY) {
            list.insert(0, Deed::Copy);
        }
        if has(DROP) {
            // "Borra todo" is about more than what is selected.
            return if list.is_empty() && !has(&["todo"]) { one(Deed::Delete) } else { None };
        }
        if list.is_empty() && has(RELEASE) {
            list.push(Deed::Release);
        }
    } else if has(DROP) || has(COPY) || has(TURN) || held {
        return None;
    } else if tool.is_some() || has(PEN) || color.is_some() && has(&["color", "colour", "tinta"]) {
        if goes {
            return None;
        }
        list.push(Deed::Tool(tool.unwrap_or("pen")));
        list.extend(color.map(Deed::Pen));
        if has(THICK) || has(THIN) {
            list.push(Deed::Thick(if has(THICK) { 1.5 } else { 0.66 }));
        }
    } else if has(&["zoom", "acerca", "acercate", "acercar"]) || has(&["aleja", "alejate", "alejar"]) {
        let out = has(FARTHER) || has(SMALL);
        let by = much(1.15, 1.35, 1.9);
        list.push(Deed::Zoom(if out { 1.0 / by } else { by }));
    } else if goes || aims && has(&["mas", "more"]) {
        let place = has(GOES) || has(PAGES);
        if let (Some(n), true, None) = (number.filter(|n| *n >= 1.0), has(PAGES), unit) {
            let n = n as i32;
            list.push(if has(NEXT) || y > 0.0 { Deed::Step(n) } else if has(BEFORE) || y < 0.0 { Deed::Step(-n) } else { Deed::Page(n as u32) });
        } else if has(NEXT) {
            list.push(Deed::Step(1));
        } else if has(BEFORE) {
            list.push(Deed::Step(-1));
        } else if place && (has(FIRST) || y < 0.0 && has(&["todo"])) {
            list.push(Deed::Page(1));
        } else if place && (has(LAST) || y > 0.0 && has(&["todo"])) {
            list.push(Deed::Page(0));
        } else if aims {
            list.push(Deed::Scroll(x * much(0.2, 0.5, 0.9), y * much(0.25, 0.6, 1.2)));
        }
    }
    (!list.is_empty()).then_some(Deeds { list, file })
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

    #[test]
    fn what_they_want_done_is_understood_without_the_model() {
        use Deed::*;
        let on = |w: &str| deeds(w, true).map(|d| d.list);
        let off = |w: &str| deeds(w, false).map(|d| (d.list, d.file));
        for (w, d) in [
            ("muévelo a la derecha", vec![Move(57.0, 0.0)]),
            ("un poco más abajo, por favor", vec![Move(0.0, 19.0)]),
            ("muévelo dos centímetros a la izquierda", vec![Move(-75.6, 0.0)]),
            ("Hazlo más grande", vec![Scale(1.4)]),
            ("más pequeño y en rojo", vec![Scale(0.72), Color("#E81010")]),
            ("el doble de grande", vec![Scale(2.0)]),
            ("la mitad de grande", vec![Scale(0.5)]),
            ("cambia el color a verde", vec![Color("#1E8E3E")]),
            ("cambia el color del boli a azul", vec![Color("#002FD9")]),
            ("hazlo más grueso", vec![Thick(1.6)]),
            ("gíralo un poco a la izquierda", vec![Turn(-10.0)]),
            ("gíralo 45 grados", vec![Turn(45.0)]),
            ("duplícalo y ponlo más abajo", vec![Copy, Move(0.0, 57.0)]),
            ("bórralo", vec![Delete]),
            ("elimina eso", vec![Delete]),
            ("suéltalo", vec![Release]),
            ("deshaz", vec![Undo]),
            ("un poco más", vec![Again]),
            // What moves the view is not for the selection.
            ("baja un poco", vec![Scroll(0.0, 0.25)]),
            ("página siguiente", vec![Step(1)]),
        ] {
            assert_eq!(on(w), Some(d), "{w}");
        }
        for (w, d, file) in [
            ("ve a la página anterior", Step(-1), None),
            ("siguiente página", Step(1), None),
            ("pasa a la siguiente en el pdf", Step(1), Some(true)),
            ("ve a la página cinco", Page(5), None),
            ("ve a la página 3 del pdf", Page(3), Some(true)),
            ("ve al final", Page(0), None),
            ("sube arriba del todo", Page(1), None),
            ("baja un poco", Scroll(0.0, 0.25), None),
            ("sube", Scroll(0.0, -0.6), None),
            ("baja más", Scroll(0.0, 0.6), None),
            ("más a la derecha", Scroll(0.5, 0.0), None),
            ("ve a la izquierda en el documento de al lado", Scroll(-0.5, 0.0), Some(true)),
            ("baja un poco en mi libreta", Scroll(0.0, 0.25), Some(false)),
            ("scroll down", Scroll(0.0, 0.6), None),
            ("acércate un poco", Zoom(1.15), None),
            ("otra vez", Again, None),
        ] {
            assert_eq!(off(w), Some((vec![d], file)), "{w}");
        }
        assert_eq!(off("usa el boli rojo"), Some((vec![Tool("pen"), Pen("#E81010")], None)));
        assert_eq!(off("coge la goma"), Some((vec![Tool("eraser")], None)));
        // One word that is not known, or nothing to do it to: the model.
        for w in ["ponlo debajo del título", "pon el título en rojo", "borra la segunda línea", "no, más arriba", "borra todo", "muévelo a la página del ejercicio", "¿qué es esto?", "sube el volumen"] {
            assert_eq!(on(w), None, "{w}");
        }
        for w in ["bórralo", "más grande", "muévelo a la derecha", "derecha", "rojo", "la página", "vale", "qué grande", "pon el pdf", "duplícalo"] {
            assert_eq!(off(w), None, "{w}");
        }
    }
}
