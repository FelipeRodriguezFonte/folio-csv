//! Genera pedidos ficticios reproducibles para la prueba de 5 GB de Folio CSV.
use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::time::Instant;

struct Rng(u64);
impl Rng {
    fn pick(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E3779B97F4A7C15);
        let mut v = self.0;
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
        v ^= v >> 31;
        (((v as u128) * (n as u128)) >> 64) as usize
    }
}
fn main() -> io::Result<()> {
    let path = "datos-prueba/Pedidos-5GB.csv";
    std::fs::create_dir_all("datos-prueba")?;
    if std::path::Path::new(path).exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "Ya existe datos-prueba/Pedidos-5GB.csv. Se conserva el fichero original.",
        ));
    }
    let partial = format!("{path}.part");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)?;
    let mut out = BufWriter::with_capacity(2 * 1024 * 1024, file);
    let mut rng = Rng(0x97eab305a66f4ecd);
    let mut dates = Vec::new();
    for year in 2021..=2026 {
        for (m, days) in [
            31,
            if year == 2024 { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ]
        .iter()
        .enumerate()
        {
            for day in 1..=*days {
                if year == 2026 && m == 11 && day > 24 {
                    break;
                }
                dates.push(format!("{year}-{:02}-{day:02}", m + 1));
            }
        }
    }
    let locations = [
        ("Madrid", "Madrid"),
        ("Barcelona", "Cataluña"),
        ("Sevilla", "Andalucía"),
        ("Valencia", "Comunitat Valenciana"),
        ("Bilbao", "País Vasco"),
        ("Zaragoza", "Aragón"),
        ("Vigo", "Galicia"),
        ("Málaga", "Andalucía"),
        ("León", "Castilla y León"),
        ("Cádiz", "Andalucía"),
        ("Córdoba", "Andalucía"),
        ("A Coruña", "Galicia"),
        ("Santiago de Compostela", "Galicia"),
        ("Gijón", "Asturias"),
        ("Oviedo", "Asturias"),
        ("Granada", "Andalucía"),
        ("Santander", "Cantabria"),
        ("Logroño", "La Rioja"),
        ("Donostia", "País Vasco"),
        ("Almería", "Andalucía"),
        ("Murcia", "Murcia"),
        ("Elche", "Comunitat Valenciana"),
        ("Toledo", "Castilla-La Mancha"),
        ("Palma", "Illes Balears"),
        ("Las Palmas", "Canarias"),
        ("Pamplona", "Navarra"),
        ("Badajoz", "Extremadura"),
        ("Tarragona", "Cataluña"),
        ("Salamanca", "Castilla y León"),
        ("Girona", "Cataluña"),
        ("Santa Cruz de Tenerife", "Canarias"),
        ("Valladolid", "Castilla y León"),
        ("Segovia", "Castilla y León"),
        ("Lugo", "Galicia"),
        ("Huelva", "Andalucía"),
        ("Alicante", "Comunitat Valenciana"),
    ];
    let products = [
        ("Informática", "Monitor 27 pulgadas", 24990),
        ("Informática", "Ratón inalámbrico", 1899),
        ("Informática", "Portátil 14 pulgadas", 119900),
        ("Informática", "Teclado mecánico", 9950),
        ("Hogar", "Aspirador de mano", 7990),
        ("Hogar", "Cafetera italiana", 3275),
        ("Hogar", "Sofá modular", 89999),
        ("Hogar", "Mesa de roble", 34500),
        ("Hogar", "Lámpara de pie", 6799),
        ("Sonido", "Altavoz portátil", 8500),
        ("Sonido", "Auriculares", 14295),
        ("Sonido", "Micrófono USB", 11500),
        ("Deporte", "Bicicleta de montaña", 72500),
        ("Deporte", "Esterilla", 2499),
        ("Deporte", "Balón", 1875),
        ("Deporte", "Zapatillas", 7399),
        ("Papelería", "Cuaderno A5", 495),
        ("Papelería", "Bolígrafo azul", 150),
        ("Papelería", "Agenda semanal", 1099),
        ("Fotografía", "Cámara digital", 87900),
        ("Fotografía", "Objetivo 50 mm", 35900),
        ("Fotografía", "Trípode", 5699),
        ("Jardín", "Maceta de barro", 1250),
        ("Jardín", "Manguera 20 m", 3095),
        ("Jardín", "Barbacoa portátil", 18900),
        ("Viaje", "Maleta de cabina", 14950),
        ("Viaje", "Mochila 30 L", 6450),
        ("Viaje", "Neceser", 1890),
        ("Libros", "Atlas ilustrado", 3990),
        ("Libros", "Novela histórica", 2190),
        ("Libros", "Recetario", 2995),
        ("Moda", "Abrigo", 15900),
        ("Moda", "Camisa de lino", 4900),
        ("Moda", "Cinturón", 2950),
        ("Electrónica", "Reloj deportivo", 22790),
        ("Electrónica", "Teléfono móvil", 65500),
        ("Electrónica", "Batería externa", 2750),
    ];
    let first = [
        "Lucía", "Adrián", "Lola", "Valeria", "Óscar", "Marta", "Luis", "Ana", "Javier", "Pau",
        "Matilde", "Alba", "Álex", "Sandra", "María", "Íñigo", "Carlos", "Nora", "Marcos", "Inés",
        "Vera", "Leo", "Sofía", "César", "Clara", "Hugo", "Sergio", "Leire", "Daniel", "Lara",
        "Brais", "Emma", "Noa", "Iker", "Alicia", "Carmen", "Rubén", "Eva", "Andrés", "Julia",
    ];
    let last = [
        "López",
        "Alonso",
        "Díaz",
        "García",
        "Pérez",
        "Méndez",
        "Sánchez",
        "Navarro",
        "Gómez",
        "Martínez",
        "Fernández",
        "Núñez",
        "Suárez",
        "Vázquez",
        "Iglesias",
        "Alarcón",
        "Soler",
        "Álvarez",
        "Ruiz",
        "Moreno",
        "González",
        "Garrido",
        "Gil",
        "Romero",
        "Castro",
        "Torres",
        "Vega",
        "Ramos",
        "Giménez",
        "Hidalgo",
        "Molina",
        "Sanz",
        "Cabrera",
        "Blanco",
        "Del Río",
        "Marín",
        "Márquez",
        "Ortega",
        "Peña",
        "Muñoz",
        "Vidal",
    ];
    let notes = [
        "Entrega por la tarde",
        "Llamar antes de entregar",
        "Envolver para regalo",
        "Recogida en tienda",
        "Sin embalaje adicional",
        "Revisar dirección",
        "Entrega en recepción",
        "Factura solicitada",
        "No dejar en el portal",
        "Cliente recurrente",
        "Pedido de empresa",
        "Entrega antes de las 14:00",
        "Punto de recogida",
        "\"Portería; preguntar por el pedido\"",
        "\"Color solicitado: \"\"azul océano\"\"\"",
        "Conservar justificante",
    ];
    let start = Instant::now();
    let header="Pedido;Fecha;Ciudad;Estado;Importe;Canal;Categoría;Producto;Unidades;Precio unitario;Descuento pct;Cliente;Comunidad;Pago;Prioridad;Valoración;Notas\n";
    out.write_all(header.as_bytes())?;
    let mut bytes = header.len();
    let mut i = 0usize;
    let mut check = 0;
    let mut empty = 0;
    let mut multiline = 0;
    let mut buf = Vec::with_capacity(512);
    loop {
        let n = i + 1;
        let date = &dates[rng.pick(dates.len())];
        let loc = match rng.pick(100) {
            0..=9 => 0,
            10..=17 => 1,
            18..=22 => 2,
            23..=27 => 3,
            _ => 4 + rng.pick(locations.len() - 4),
        };
        let (city, region) = locations[loc];
        let state = match rng.pick(100) {
            0..=53 => "Entregado",
            54..=70 => "En tránsito",
            71..=84 => "Pendiente",
            85..=90 => "Cancelado",
            91..=96 => "Devuelto",
            _ => "Incidencia",
        };
        let channel = [
            "Web",
            "Web",
            "Tienda",
            "Tienda",
            "App",
            "App",
            "Web",
            "Teléfono",
            "Mayorista",
            "Marketplace",
        ][rng.pick(10)];
        let (category, product, price) = products[rng.pick(products.len())];
        let qty = if channel == "Mayorista" {
            6 + rng.pick(45)
        } else {
            [1, 1, 1, 1, 2, 2, 2, 3, 4, 5][rng.pick(10)]
        };
        let discount = [0, 0, 0, 0, 0, 5, 10, 10, 15, 20, 25, 30][rng.pick(12)];
        let amount = (price * qty * (100 - discount) + 50) / 100;
        let payment = [
            "Tarjeta",
            "Tarjeta",
            "Bizum",
            "Transferencia",
            "PayPal",
            "Efectivo",
            "Financiación",
            "Tarjeta",
        ][rng.pick(8)];
        let priority = [
            "Normal", "Normal", "Normal", "Normal", "Normal", "Alta", "Alta", "Baja", "Urgente",
            "Baja",
        ][rng.pick(10)];
        let rating = if state == "Entregado" && rng.pick(100) < 65 {
            ["1", "2", "3", "4", "4", "4", "5", "5", "5", "5"][rng.pick(10)]
        } else if state == "Devuelto" && rng.pick(2) == 0 {
            ["1", "2", "3"][rng.pick(3)]
        } else {
            ""
        };
        let note = match rng.pick(1000) {
            0..=4 => "\"Avisar al llegar\nEntregar en recepción\"",
            5..=499 => "",
            _ => notes[rng.pick(notes.len())],
        };
        let name = first[rng.pick(first.len())];
        let surname = last[rng.pick(last.len())];
        buf.clear();
        writeln!(buf,"PED-{n:08};{date};{city};{state};{},{:02};{channel};{category};{product};{qty};{},{:02};{discount};{name} {surname};{region};{payment};{priority};{rating};{note}",amount/100,amount%100,price/100,price%100)?;
        if bytes + buf.len() > 5_000_000_000 {
            break;
        }
        out.write_all(&buf)?;
        bytes += buf.len();
        i = n;
        if city == "Madrid" && state == "En tránsito" && amount >= 50000 {
            check += 1;
        }
        if note.is_empty() {
            empty += 1;
        }
        if note.contains('\n') {
            multiline += 1;
        }
        if i % 5_000_000 == 0 {
            eprintln!("{i} filas, {bytes} bytes");
        }
    }
    out.flush()?;
    out.get_ref().sync_all()?;
    drop(out);
    std::fs::rename(partial, path)?;
    println!("filas={i}, columnas=17, bytes={bytes}, Madrid + En tránsito + Importe >= 500: {check}, Notas vacías: {empty}, multilínea: {multiline}, tiempo={:?}",start.elapsed());
    Ok(())
}
