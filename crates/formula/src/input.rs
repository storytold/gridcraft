//! Localized aliases accepted at user-entry boundaries; file syntax stays English.

use crate::{Expr, ParseError, parser};

/// Formula-entry syntax selected by the interface language. Other interface languages
/// currently use the canonical English function table until a translation table is supplied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormulaLocale {
    #[default]
    En,
    Es,
    Ru,
}

const SPANISH: &[(&str, &str)] = &[
    ("SUM", "SUMA"),
    ("AVERAGE", "PROMEDIO"),
    ("IF", "SI"),
    ("COUNT", "CONTAR"),
    ("SUMIF", "SUMAR.SI"),
    ("COUNTIF", "CONTAR.SI"),
    ("VLOOKUP", "BUSCARV"),
    ("TODAY", "HOY"),
    // Financial block (#1986): the loan-schedule and investment staples.
    ("NPV", "VNA"),
    ("IRR", "TIR"),
    ("PMT", "PAGO"),
    ("PV", "VA"),
    ("FV", "VF"),
    ("TRUE", "VERDADERO"),
    ("FALSE", "FALSO"),
];

// The Russian function-name table, from the ru-RU Excel aliases (tools/build_ru_names.py keeps
// it in sync; entries whose Russian name is unknown keep the canonical spelling, which the
// lookups below then resolve to themselves).
// Visible to the regression tests in tests/it: they check the whole table for alias
// collisions, which a hand-picked list of names cannot.
pub(crate) const RUSSIAN: &[(&str, &str)] = &[
    ("ACCRINT", "НАКОПДОХОД"),
    ("ACCRINTM", "НАКОПДОХОДПОГАШ"),
    ("ADDRESS", "АДРЕС"),
    ("AGGREGATE", "АГРЕГАТ"),
    ("AND", "И"),
    ("AREAS", "ОБЛАСТИ"),
    ("ARRAYTOTEXT", "МАССИВВТЕКСТ"),
    ("AVEDEV", "СРОТКЛ"),
    ("AVERAGE", "СРЗНАЧ"),
    ("AVERAGEA", "СРЗНАЧА"),
    ("AVERAGEIF", "СРЗНАЧЕСЛИ"),
    ("AVERAGEIFS", "СРЗНАЧЕСЛИМН"),
    ("BAHTTEXT", "БАТТЕКСТ"),
    ("BESSELI", "БЕССЕЛЬ.I"),
    ("BESSELJ", "БЕССЕЛЬ.J"),
    ("BESSELK", "БЕССЕЛЬ.K"),
    ("BESSELY", "БЕССЕЛЬ.Y"),
    ("BETA.DIST", "БЕТА.РАСП"),
    ("BETA.INV", "БЕТА.ОБР"),
    ("BETADIST", "БЕТАРАСП"),
    ("BETAINV", "БЕТАОБР"),
    ("BIN2DEC", "ДВ.В.ДЕС"),
    ("BIN2HEX", "ДВ.В.ШЕСТН"),
    ("BIN2OCT", "ДВ.В.ВОСЬМ"),
    ("BINOM.DIST", "БИНОМ.РАСП"),
    ("BINOM.DIST.RANGE", "БИНОМ.РАСП.ДИАП"),
    ("BINOM.INV", "БИНОМ.ОБР"),
    ("BINOMDIST", "БИНОМРАСП"),
    ("BITAND", "БИТ.И"),
    ("BITLSHIFT", "БИТ.СДВИГЛ"),
    ("BITOR", "БИТ.ИЛИ"),
    ("BITRSHIFT", "БИТ.СДВИГП"),
    ("BITXOR", "БИТ.ИСКЛИЛИ"),
    ("BYCOL", "ПОСТОЛБ"),
    ("BYROW", "ПОСТРОК"),
    ("CEILING", "ОКРВВЕРХ"),
    ("CEILING.MATH", "ОКРВВЕРХ.МАТ"),
    ("CEILING.PRECISE", "ОКРВВЕРХ.ТОЧН"),
    ("CELL", "ЯЧЕЙКА"),
    ("CHAR", "СИМВОЛ"),
    ("CHIDIST", "ХИ2РАСП"),
    ("CHIINV", "ХИ2ОБР"),
    ("CHISQ.DIST", "ХИ2.РАСП"),
    ("CHISQ.DIST.RT", "ХИ2.РАСП.ПХ"),
    ("CHISQ.INV", "ХИ2.ОБР"),
    ("CHISQ.INV.RT", "ХИ2.ОБР.ПХ"),
    ("CHISQ.TEST", "ХИ2.ТЕСТ"),
    ("CHITEST", "ХИ2ТЕСТ"),
    ("CHOOSE", "ВЫБОР"),
    ("CHOOSECOLS", "ВЫБОРСТОЛБЦ"),
    ("CHOOSEROWS", "ВЫБОРСТРОК"),
    ("CLEAN", "ПЕЧСИМВ"),
    ("CODE", "КОДСИМВ"),
    ("COLUMN", "СТОЛБЕЦ"),
    ("COLUMNS", "ЧИСЛСТОЛБ"),
    ("COMBIN", "ЧИСЛКОМБ"),
    ("COMBINA", "ЧИСЛКОМБА"),
    ("COMPLEX", "КОМПЛЕКСН"),
    ("CONCAT", "СЦЕП"),
    ("CONCATENATE", "СЦЕПИТЬ"),
    ("CONFIDENCE", "ДОВЕРИТ"),
    ("CONFIDENCE.NORM", "ДОВЕРИТ.НОРМ"),
    ("CONFIDENCE.T", "ДОВЕРИТ.СТЬЮДЕНТ"),
    ("CONVERT", "ПРЕОБР"),
    ("CORREL", "КОРРЕЛ"),
    ("COUNT", "СЧЁТ"),
    ("COUNTA", "СЧЁТЗ"),
    ("COUNTBLANK", "СЧИТАТЬПУСТОТЫ"),
    ("COUNTIF", "СЧЁТЕСЛИ"),
    ("COUNTIFS", "СЧЁТЕСЛИМН"),
    ("COUPDAYBS", "ДНЕЙКУПОНДО"),
    ("COUPDAYS", "ДНЕЙКУПОН"),
    ("COUPDAYSNC", "ДНЕЙКУПОНПОСЛЕ"),
    ("COUPNCD", "ДАТАКУПОНПОСЛЕ"),
    ("COUPNUM", "ЧИСЛКУПОН"),
    ("COUPPCD", "ДАТАКУПОНДО"),
    ("COVAR", "КОВАР"),
    ("COVARIANCE.P", "КОВАРИАЦИЯ.Г"),
    ("COVARIANCE.S", "КОВАРИАЦИЯ.В"),
    ("CRITBINOM", "КРИТБИНОМ"),
    ("CUBEKPIMEMBER", "КУБЭЛЕМЕНТКИП"),
    ("CUBEMEMBER", "КУБЭЛЕМЕНТ"),
    ("CUBEMEMBERPROPERTY", "КУБСВОЙСТВОЭЛЕМЕНТА"),
    ("CUBESET", "КУБМНОЖЕСТВО"),
    ("CUBESETCOUNT", "КУБЧИСЛОЭЛМНОЖ"),
    ("CUBEVALUE", "КУБЗНАЧЕНИЕ"),
    ("CUMIPMT", "ОБЩПЛАТ"),
    ("CUMPRINC", "ОБЩДОХОД"),
    ("DATE", "ДАТА"),
    ("DATEDIF", "РАЗНДАТ"),
    ("DATEVALUE", "ДАТАЗНАЧ"),
    ("DAVERAGE", "БСРЗНАЧ"),
    ("DAY", "ДЕНЬ"),
    ("DAYS", "ДНИ"),
    ("DAYS360", "ДНЕЙ360"),
    ("DB", "ФУО"),
    ("DCOUNT", "БСЧЁТ"),
    ("DCOUNTA", "БСЧЁТА"),
    ("DDB", "ДДОБ"),
    ("DEC2BIN", "ДЕС.В.ДВ"),
    ("DEC2HEX", "ДЕС.В.ШЕСТН"),
    ("DEC2OCT", "ДЕС.В.ВОСЬМ"),
    ("DECIMAL", "ДЕС"),
    ("DEGREES", "ГРАДУСЫ"),
    ("DELTA", "ДЕЛЬТА"),
    ("DEVSQ", "КВАДРОТКЛ"),
    ("DGET", "БИЗВЛЕЧЬ"),
    ("DISC", "СКИДКА"),
    ("DMAX", "БМАКС"),
    ("DMIN", "БМИН"),
    ("DOLLAR", "РУБЛЬ"),
    ("DOLLARDE", "ДОЛЛДЕС"),
    ("DOLLARFR", "ДОЛЛДРОБ"),
    ("DPRODUCT", "БПРОИЗВЕД"),
    ("DSTDEV", "БСТАНДОТКЛ"),
    ("DSTDEVP", "БСТАНДОТКЛП"),
    ("DSUM", "БДСУММ"),
    ("DURATION", "ДЛИТ"),
    ("DVAR", "БДИСП"),
    ("DVARP", "БДИСПП"),
    ("EDATE", "ДАТАМЕС"),
    ("EFFECT", "ЭФФЕКТ"),
    ("EOMONTH", "КОНМЕСЯЦА"),
    ("ERF", "ФОШ"),
    ("ERF.PRECISE", "ФОШ.ТОЧН"),
    ("ERFC", "ДФОШ"),
    ("ERFC.PRECISE", "ДФОШ.ТОЧН"),
    ("ERROR.TYPE", "ТИП.ОШИБКИ"),
    ("EVEN", "ЧЁТН"),
    ("EXACT", "СОВПАД"),
    ("EXPON.DIST", "ЭКСП.РАСП"),
    ("EXPONDIST", "ЭКСПРАСП"),
    ("F.DIST", "F.РАСП"),
    ("F.DIST.RT", "F.РАСП.ПХ"),
    ("F.INV", "F.ОБР"),
    ("F.INV.RT", "F.ОБР.ПХ"),
    ("F.TEST", "F.ТЕСТ"),
    ("FACT", "ФАКТР"),
    ("FACTDOUBLE", "ДВФАКТР"),
    ("FALSE", "ЛОЖЬ"),
    ("FDIST", "FРАСП"),
    ("FILTER", "ФИЛЬТР"),
    ("FIND", "НАЙТИ"),
    ("FINDB", "НАЙТИБ"),
    ("FINV", "FОБР"),
    ("FISHER", "ФИШЕР"),
    ("FISHERINV", "ФИШЕРОБР"),
    ("FIXED", "ФИКСИРОВАН"),
    ("FLOOR", "ОКРВНИЗ"),
    ("FLOOR.MATH", "ОКРВНИЗ.МАТ"),
    ("FLOOR.PRECISE", "ОКРВНИЗ.ТОЧН"),
    ("FORECAST", "ПРЕДСКАЗ"),
    ("FORECAST.ETS", "ПРЕДСКАЗ.ETS"),
    ("FORECAST.ETS.CONFINT", "ПРЕДСКАЗ.ETS.ДОВИНТЕРВАЛ"),
    ("FORECAST.ETS.SEASONALITY", "ПРЕДСКАЗ.ETS.СЕЗОННОСТЬ"),
    ("FORECAST.ETS.STAT", "ПРЕДСКАЗ.ETS.СТАТ"),
    ("FORECAST.LINEAR", "ПРЕДСКАЗ.ЛИНЕЙНЫЙ"),
    ("FORMULATEXT", "Ф.ТЕКСТ"),
    ("FREQUENCY", "ЧАСТОТА"),
    ("FTEST", "FТЕСТ"),
    ("FV", "БС"),
    ("FVSCHEDULE", "БЗРАСПИС"),
    ("GAMMA", "ГАММА"),
    ("GAMMA.DIST", "ГАММА.РАСП"),
    ("GAMMA.INV", "ГАММА.ОБР"),
    ("GAMMADIST", "ГАММАРАСП"),
    ("GAMMAINV", "ГАММАОБР"),
    ("GAMMALN", "ГАММАНЛОГ"),
    ("GAMMALN.PRECISE", "ГАММАНЛОГ.ТОЧН"),
    ("GAUSS", "ГАУСС"),
    ("GCD", "НОД"),
    ("GEOMEAN", "СРГЕОМ"),
    ("GESTEP", "ПОРОГ"),
    ("GETPIVOTDATA", "ПОЛУЧИТЬ.ДАННЫЕ.СВОДНОЙ.ТАБЛИЦЫ"),
    ("GROWTH", "РОСТ"),
    ("HARMEAN", "СРГАРМ"),
    ("HEX2BIN", "ШЕСТН.В.ДВ"),
    ("HEX2DEC", "ШЕСТН.В.ДЕС"),
    ("HEX2OCT", "ШЕСТН.В.ВОСЬМ"),
    ("HLOOKUP", "ГПР"),
    ("HOUR", "ЧАС"),
    ("HYPERLINK", "ГИПЕРССЫЛКА"),
    ("HYPGEOM.DIST", "ГИПЕРГЕОМ.РАСП"),
    ("HYPGEOMDIST", "ГИПЕРГЕОМРАСП"),
    ("IF", "ЕСЛИ"),
    ("IFERROR", "ЕСЛИОШИБКА"),
    ("IFNA", "ЕСНД"),
    ("IFS", "УСЛОВИЯ"),
    ("IMABS", "МНИМ.ABS"),
    ("IMAGINARY", "МНИМ.ЧАСТЬ"),
    ("IMARGUMENT", "МНИМ.АРГ"),
    ("IMCONJUGATE", "МНИМ.СОПРЯЖ"),
    ("IMCOS", "МНИМ.COS"),
    ("IMDIV", "МНИМ.ДЕЛ"),
    ("IMEXP", "МНИМ.EXP"),
    ("IMLN", "МНИМ.LN"),
    ("IMLOG10", "МНИМ.LOG10"),
    ("IMLOG2", "МНИМ.LOG2"),
    ("IMPOWER", "МНИМ.СТЕПЕНЬ"),
    ("IMPRODUCT", "МНИМ.ПРОИЗВ"),
    ("IMREAL", "МНИМ.ВЕЩ"),
    ("IMSIN", "МНИМ.SIN"),
    ("IMSQRT", "МНИМ.КОРЕНЬ"),
    ("IMSUB", "МНИМ.РАЗН"),
    ("IMSUM", "МНИМ.СУММ"),
    ("INDEX", "ИНДЕКС"),
    ("INDIRECT", "ДВССЫЛ"),
    ("INT", "ЦЕЛОЕ"),
    ("INTERCEPT", "ОТРЕЗОК"),
    ("INTRATE", "ИНОРМА"),
    ("IPMT", "ПРПЛТ"),
    ("IRR", "ВСД"),
    ("ISBLANK", "ЕПУСТО"),
    ("ISERR", "ЕОШ"),
    ("ISERROR", "ЕОШИБКА"),
    ("ISEVEN", "ЕЧЁТ"),
    ("ISFORMULA", "ЕФОРМУЛА"),
    ("ISLOGICAL", "ЕЛОГИЧ"),
    ("ISNA", "ЕНД"),
    ("ISNONTEXT", "ЕНЕТЕКСТ"),
    ("ISNUMBER", "ЕЧИСЛО"),
    ("ISO.CEILING", "ОКРВВЕРХ.ТОЧНО"),
    ("ISODD", "ЕНЕЧЁТ"),
    ("ISOWEEKNUM", "НОМНЕДЕЛИ.ISO"),
    ("ISPMT", "ПРОЦПЛАТ"),
    ("ISREF", "ЕССЫЛКА"),
    ("ISTEXT", "ЕТЕКСТ"),
    ("KURT", "ЭКСЦЕСС"),
    ("LARGE", "НАИБОЛЬШИЙ"),
    ("LCM", "НОК"),
    ("LEFT", "ЛЕВСИМВ"),
    ("LEFTB", "ЛЕВСИМВБ"),
    ("LEN", "ДЛСТР"),
    ("LENB", "ДЛСТРБ"),
    ("LINEST", "ЛИНЕЙН"),
    ("LOGEST", "ЛГРФПРИБЛ"),
    ("LOGINV", "ЛОГНОРМОБР"),
    ("LOGNORM.DIST", "ЛОГНОРМ.РАСП"),
    ("LOGNORM.INV", "ЛОГНОРМ.ОБР"),
    ("LOGNORMDIST", "ЛОГНОРМРАСП"),
    ("LOOKUP", "ПРОСМОТР"),
    ("LOWER", "СТРОЧН"),
    ("MATCH", "ПОИСКПОЗ"),
    ("MAX", "МАКС"),
    ("MAXA", "МАКСА"),
    ("MAXIFS", "МАКСЕСЛИ"),
    ("MDETERM", "МОПРЕД"),
    ("MDURATION", "МДЛИТ"),
    ("MEDIAN", "МЕДИАНА"),
    ("MID", "ПСТР"),
    ("MIDB", "ПСТРБ"),
    ("MIN", "МИН"),
    ("MINA", "МИНА"),
    ("MINIFS", "МИНЕСЛИ"),
    ("MINUTE", "МИНУТЫ"),
    ("MINVERSE", "МОБР"),
    ("MIRR", "МВСД"),
    ("MMULT", "МУМНОЖ"),
    ("MOD", "ОСТАТ"),
    ("MODE", "МОДА"),
    ("MODE.MULT", "МОДА.НСКЛ"),
    ("MODE.SNGL", "МОДА.ОДН"),
    ("MONTH", "МЕСЯЦ"),
    ("MROUND", "ОКРУГЛТ"),
    ("MULTINOMIAL", "МУЛЬТИНОМ"),
    ("N", "Ч"),
    ("NA", "НД"),
    ("NEGBINOM.DIST", "ОТРБИНОМ.РАСП"),
    ("NEGBINOMDIST", "ОТРБИНОМРАСП"),
    ("NETWORKDAYS", "ЧИСТРАБДНИ"),
    ("NETWORKDAYS.INTL", "ЧИСТРАБДНИ.МЕЖД"),
    ("NOMINAL", "НОМИНАЛ"),
    ("NORM.DIST", "НОРМ.РАСП"),
    ("NORM.INV", "НОРМ.ОБР"),
    ("NORM.S.DIST", "НОРМ.СТ.РАСП"),
    ("NORM.S.INV", "НОРМ.СТ.ОБР"),
    ("NORMDIST", "НОРМРАСП"),
    ("NORMINV", "НОРМОБР"),
    ("NORMSDIST", "НОРМСТРАСП"),
    ("NORMSINV", "НОРМСТОБР"),
    ("NOT", "НЕ"),
    ("NOW", "ТДАТА"),
    ("NPER", "КПЕР"),
    ("NPV", "ЧПС"),
    ("NUMBERVALUE", "ЧЗНАЧ"),
    ("OCT2BIN", "ВОСЬМ.В.ДВ"),
    ("OCT2DEC", "ВОСЬМ.В.ДЕС"),
    ("OCT2HEX", "ВОСЬМ.В.ШЕСТН"),
    ("ODD", "НЕЧЁТ"),
    ("ODDFPRICE", "ЦЕНАПЕРВНЕРЕГ"),
    ("ODDFYIELD", "ДОХОДПЕРВНЕРЕГ"),
    ("ODDLPRICE", "ЦЕНАПОСЛНЕРЕГ"),
    ("ODDLYIELD", "ДОХОДПОСЛНЕРЕГ"),
    ("OFFSET", "СМЕЩ"),
    ("OR", "ИЛИ"),
    ("PEARSON", "ПИРСОН"),
    ("PERCENTILE", "ПЕРСЕНТИЛЬ"),
    ("PERCENTILE.EXC", "ПЕРСЕНТИЛЬ.ИСКЛ"),
    ("PERCENTILE.INC", "ПЕРСЕНТИЛЬ.ВКЛ"),
    ("PERCENTRANK", "ПРОЦЕНТРАНГ"),
    ("PERCENTRANK.EXC", "ПРОЦЕНТРАНГ.ИСКЛ"),
    ("PERCENTRANK.INC", "ПРОЦЕНТРАНГ.ВКЛ"),
    ("PERMUT", "ПЕРЕСТ"),
    ("PERMUTATIONA", "ПЕРЕСТА"),
    ("PHI", "ФИ"),
    ("PHONETIC", "ФОНЕТИЧЕСКИЙ"),
    ("PI", "ПИ"),
    ("PMT", "ПЛТ"),
    ("POISSON", "ПУАССОН"),
    ("POISSON.DIST", "ПУАССОН.РАСП"),
    ("POWER", "СТЕПЕНЬ"),
    ("PPMT", "ОСНПЛТ"),
    ("PRICE", "ЦЕНА"),
    ("PRICEDISC", "ЦЕНАСКИДКА"),
    ("PRICEMAT", "ЦЕНАПОГАШ"),
    ("PROB", "ВЕРОЯТНОСТЬ"),
    ("PRODUCT", "ПРОИЗВЕД"),
    ("PROPER", "ПРОПНАЧ"),
    ("PV", "ПС"),
    ("QUARTILE", "КВАРТИЛЬ"),
    ("QUARTILE.EXC", "КВАРТИЛЬ.ИСКЛ"),
    ("QUARTILE.INC", "КВАРТИЛЬ.ВКЛ"),
    ("QUOTIENT", "ЧАСТНОЕ"),
    ("RADIANS", "РАДИАНЫ"),
    ("RAND", "СЛЧИС"),
    ("RANDARRAY", "СЛУЧМАССИВ"),
    ("RANDBETWEEN", "СЛУЧМЕЖДУ"),
    ("RANK", "РАНГ"),
    ("RANK.AVG", "РАНГ.СР"),
    ("RANK.EQ", "РАНГ.РВ"),
    ("RATE", "СТАВКА"),
    ("RECEIVED", "ПОЛУЧЕНО"),
    ("REPLACE", "ЗАМЕНИТЬ"),
    ("REPLACEB", "ЗАМЕНИТЬБ"),
    ("REPT", "ПОВТОР"),
    ("RIGHT", "ПРАВСИМВ"),
    ("RIGHTB", "ПРАВСИМВБ"),
    ("ROMAN", "РИМСКОЕ"),
    ("ROUND", "ОКРУГЛ"),
    ("ROUNDDOWN", "ОКРУГЛВНИЗ"),
    ("ROUNDUP", "ОКРУГЛВВЕРХ"),
    ("ROW", "СТРОКА"),
    ("ROWS", "ЧСТРОК"),
    ("RSQ", "КВПИРСОН"),
    ("SEARCH", "ПОИСК"),
    ("SEARCHB", "ПОИСКБ"),
    ("SECOND", "СЕКУНДЫ"),
    ("SERIESSUM", "РЯД.СУММ"),
    ("SHEET", "ЛИСТ"),
    ("SHEETS", "ЛИСТЫ"),
    ("SIGN", "ЗНАК"),
    ("SKEW", "СКОС"),
    ("SKEW.P", "СКОС.Д"),
    ("SLN", "АПЛ"),
    ("SLOPE", "НАКЛОН"),
    ("SMALL", "НАИМЕНЬШИЙ"),
    ("SORT", "СОРТ"),
    ("SORTBY", "СОРТПО"),
    ("SQRT", "КОРЕНЬ"),
    ("SQRTPI", "КОРЕНЬПИ"),
    ("STANDARDIZE", "НОРМАЛИЗАЦИЯ"),
    ("STDEV", "СТАНДОТКЛОН"),
    ("STDEV.P", "СТАНДОТКЛОН.Г"),
    ("STDEV.S", "СТАНДОТКЛОН.В"),
    ("STDEVA", "СТАНДОТКЛОНА"),
    ("STDEVP", "СТАНДОТКЛОНП"),
    ("STDEVPA", "СТАНДОТКЛОНПА"),
    ("STEYX", "СТОШYX"),
    ("SUBSTITUTE", "ПОДСТАВИТЬ"),
    ("SUBTOTAL", "ПРОМЕЖУТОЧНЫЕ.ИТОГИ"),
    ("SUM", "СУММ"),
    ("SUMIF", "СУММЕСЛИ"),
    ("SUMIFS", "СУММЕСЛИМН"),
    ("SUMPRODUCT", "СУММПРОИЗВ"),
    ("SUMSQ", "СУММКВ"),
    ("SUMX2MY2", "СУММКВРАЗН"),
    ("SUMX2PY2", "СУММСУММКВ"),
    ("SUMXMY2", "СУММРАЗНКВ"),
    ("SWITCH", "ПЕРЕКЛ"),
    ("SYD", "АСЧ"),
    ("T.DIST", "СТЬЮДЕНТ.РАСП"),
    ("T.DIST.2T", "СТЬЮДЕНТ.РАСП.2Х"),
    ("T.DIST.RT", "СТЬЮДЕНТ.РАСП.ПХ"),
    ("T.INV", "СТЬЮДЕНТ.ОБР"),
    ("T.INV.2T", "СТЬЮДЕНТ.ОБР.2Х"),
    ("T.TEST", "СТЬЮДЕНТ.ТЕСТ"),
    ("TBILLEQ", "РАВНОКЧЕК"),
    ("TBILLPRICE", "ЦЕНАКЧЕК"),
    ("TBILLYIELD", "ДОХОДКЧЕК"),
    ("TDIST", "СТЬЮДРАСП"),
    ("TEXT", "ТЕКСТ"),
    ("TIME", "ВРЕМЯ"),
    ("TIMEVALUE", "ВРЕМЗНАЧ"),
    ("TINV", "СТЬЮДРАСПОБР"),
    ("TODAY", "СЕГОДНЯ"),
    ("TRANSPOSE", "ТРАНСП"),
    ("TREND", "ТЕНДЕНЦИЯ"),
    ("TRIM", "СЖПРОБЕЛЫ"),
    ("TRIMMEAN", "УРЕЗСРЕДНЕЕ"),
    ("TRUE", "ИСТИНА"),
    ("TRUNC", "ОТБР"),
    ("TTEST", "ТТЕСТ"),
    ("TYPE", "ТИП"),
    ("UNIQUE", "УНИК"),
    ("UPPER", "ПРОПИСН"),
    ("USDOLLAR", "ДОЛЛАР"),
    ("VALUE", "ЗНАЧЕН"),
    ("VAR", "ДИСП"),
    ("VAR.P", "ДИСП.Г"),
    ("VAR.S", "ДИСП.В"),
    ("VARA", "ДИСПА"),
    ("VARP", "ДИСПР"),
    ("VARPA", "ДИСПРА"),
    ("VDB", "ПУО"),
    ("VLOOKUP", "ВПР"),
    ("WEEKDAY", "ДЕНЬНЕД"),
    ("WEEKNUM", "НОМНЕДЕЛИ"),
    ("WEIBULL", "ВЕЙБУЛЛ"),
    ("WEIBULL.DIST", "ВЕЙБУЛЛ.РАСП"),
    ("WORKDAY", "РАБДЕНЬ"),
    ("WORKDAY.INTL", "РАБДЕНЬ.МЕЖД"),
    ("XIRR", "ЧИСТВНДОХ"),
    ("XLOOKUP", "ПРОСМОТРX"),
    ("XMATCH", "ПОИСКПОЗX"),
    ("XNPV", "ЧИСТНЗ"),
    ("XOR", "ИСКЛИЛИ"),
    ("YEAR", "ГОД"),
    ("YEARFRAC", "ДОЛЯГОДА"),
    ("YIELD", "ДОХОД"),
    ("YIELDDISC", "ДОХОДСКИДКА"),
    ("YIELDMAT", "ДОХОДПОГАШ"),
    ("Z.TEST", "Z.ТЕСТ"),
    ("ZTEST", "ЖТЕСТ"),
];

impl FormulaLocale {
    pub fn list_separator(self) -> char {
        if matches!(self, Self::Es | Self::Ru) { ';' } else { ',' }
    }
    pub fn decimal_separator(self) -> char {
        if self == Self::Es { ',' } else { '.' }
    }
    pub fn array_column_separator(self) -> char {
        if matches!(self, Self::Es | Self::Ru) { '\\' } else { ',' }
    }
    pub fn function_name(self, canonical: &str) -> &str {
        match self {
            Self::Es => SPANISH.iter().find(|(en, _)| en.eq_ignore_ascii_case(canonical)).map(|(_, es)| *es).unwrap_or(canonical),
            Self::Ru => RUSSIAN.iter().find(|(en, _)| en.eq_ignore_ascii_case(canonical)).map(|(_, ru)| *ru).unwrap_or(canonical),
            Self::En => canonical,
        }
    }
    pub fn canonical_name(self, localized: &str) -> &str {
        match self {
            Self::Es => SPANISH.iter().find(|(_, es)| es.eq_ignore_ascii_case(localized)).map(|(en, _)| *en).unwrap_or(localized),
            Self::Ru => RUSSIAN.iter().find(|(_, ru)| eq_ignore_russian(ru, localized)).map(|(en, _)| *en).unwrap_or(localized),
            Self::En => localized,
        }
    }
}

/// Parses UI input using the selected function table and separators. Existing names and
/// LET/LAMBDA bindings take precedence over aliases. File and API syntax uses [`crate::parse`].
pub fn parse_input(src: &str, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Result<Expr, ParseError> {
    let mut expr = parser::parse_syntax(src, locale)?;
    if matches!(locale, FormulaLocale::Es | FormulaLocale::Ru) {
        normalize(&mut expr, locale, &known_name, &mut Bindings::default(), 0, false)?;
        // The alias pass rewrites localized names to canonical ones, which changes the text
        // length: short Russian names (СУММ -> SUM) make the canonical form shorter, long ones
        // (СЧЁТ -> COUNT, 4 -> 5 characters) make it longer. What the engine stores and bounds
        // by MAX_FORMULA_LEN is the canonical text, so a localized formula inside the limit can
        // still canonicalize past it; Excel reports such an entry as too long rather than
        // storing a formula the evaluator would reject as a name error.
        let canonical = crate::print(&expr);
        if canonical.len() > parser::MAX_FORMULA_LEN && canonical.chars().count() > parser::MAX_FORMULA_LEN {
            return Err(ParseError { msg: format!("formula is longer than {} characters", parser::MAX_FORMULA_LEN), pos: 0 });
        }
    }
    Ok(expr)
}

/// Prints canonical expressions for editing. Name collisions retain the canonical spelling
/// so displaying then committing a formula never changes a defined-name reference.
pub fn print_input(expr: &Expr, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Result<String, ParseError> {
    // Check before cloning/printing. A flat operator chain such as A1+A2+… nests on its left
    // without nesting in the text: cloning, printing and `normalize` follow that left spine in
    // a loop, so it does not count (Excel accepts 4,096 operands, #916). Other nesting does.
    let mut pending = vec![(expr, 0usize)];
    while let Some((node, depth)) = pending.pop() {
        if depth > parser::MAX_DEPTH {
            return Err(ParseError { msg: "formula is nested too deeply".into(), pos: 0 });
        }
        match node {
            Expr::Unary(_, child) | Expr::Paren(child) => pending.push((child, depth + 1)),
            Expr::Binary(_, left, right) => {
                pending.push((left, depth));
                pending.push((right, depth + 1));
            }
            Expr::Call(_, args) => pending.extend(args.iter().map(|e| (e, depth + 1))),
            Expr::Invoke(callee, args) => {
                pending.push((callee, depth + 1));
                pending.extend(args.iter().map(|e| (e, depth + 1)));
            }
            Expr::Array(rows) => pending.extend(rows.iter().flatten().map(|e| (e, depth + 1))),
            _ => {}
        }
    }
    if locale == FormulaLocale::En {
        return Ok(crate::print(expr));
    }
    // Localized display can be longer than the canonical text (СУММ is 4 characters, SUM is 3,
    // ИСТИНА is 6, TRUE is 4), and the UI commits what it shows: display text past
    // MAX_FORMULA_LEN would parse back as "too long", so committing the displayed formula
    // unchanged would fail. Build the localized display and measure the real text — an estimate
    // cannot know which names `normalize` actually translates (a `LET`-bound `COUNT` keeps its
    // name) or how booleans grow. When it would not fit, print the plain canonical text:
    // canonical spellings and separators are input for any locale, and they never grow past the
    // limit — `parse_input` rejects expressions whose canonical text is too long, so a formula
    // that got here prints canonical text inside it.
    let plain = crate::print(expr);
    let mut expr = expr.clone();
    normalize(&mut expr, locale, &known_name, &mut Bindings::default(), 0, true)?;
    let localized = print_after_normalize(&expr, locale);
    if localized.chars().count() > parser::MAX_FORMULA_LEN {
        return Ok(plain);
    }
    Ok(localized)
}

/// Renders an expression that `normalize` already localized, at its current length: canonical
/// printing with the separators swapped to the locale's characters (`normalize` in display mode
/// already localized the names).
fn print_after_normalize(expr: &Expr, locale: FormulaLocale) -> String {
    let canonical = crate::print(expr);
    let Ok(tokens) = crate::lexer::tokenize(&canonical) else { return canonical };
    let mut out = String::new();
    let mut array_depth = 0usize;
    for token in tokens {
        use crate::lexer::Tok;
        let text = canonical.get(token.start..token.end).unwrap_or("");
        match token.tok {
            Tok::LBrace => {
                array_depth += 1;
                out.push_str(text);
            }
            Tok::RBrace => {
                array_depth = array_depth.saturating_sub(1);
                out.push_str(text);
            }
            Tok::Number(_) => out.push_str(&text.replace('.', &locale.decimal_separator().to_string())),
            Tok::Comma => out.push(if array_depth > 0 { locale.array_column_separator() } else { locale.list_separator() }),
            _ => out.push_str(text),
        }
    }
    out
}

/// Caseless compare for Cyrillic aliases (ASCII-only `eq_ignore_ascii_case` would miss it).
fn eq_ignore_russian(a: &str, b: &str) -> bool {
    // Russian Excel treats `ё` and `е` as the same letter (COUNT is СЧЁТ and СЧЕТ), so folding
    // case alone would reject the spellings users type.
    let fold = |s: &str| s.chars().flat_map(char::to_uppercase).map(|c| if c == 'Ё' { 'Е' } else { c }).collect::<Vec<_>>();
    fold(a) == fold(b)
}

pub(crate) fn boolean_alias(name: &str, locale: FormulaLocale) -> Option<bool> {
    // The parser only routes non-English locales here; English spellings are lexed as Tok::Bool.
    let (t, f) = locale.boolean_aliases();
    if eq_ignore_russian(name, t) {
        Some(true)
    } else if eq_ignore_russian(name, f) {
        Some(false)
    } else {
        None
    }
}

impl FormulaLocale {
    /// The locale's `TRUE`/`FALSE` literals, for displaying a boolean as a name.
    pub(crate) fn boolean_aliases(self) -> (&'static str, &'static str) {
        match self {
            Self::Es => ("VERDADERO", "FALSO"),
            Self::Ru => (name_true(), name_false()),
            Self::En => ("TRUE", "FALSE"),
        }
    }
}

/// The Russian `TRUE`/`FALSE` literals, so the parser and `normalize` agree on one spelling.
fn name_true() -> &'static str {
    "ИСТИНА"
}

fn name_false() -> &'static str {
    "ЛОЖЬ"
}

/// The LET/LAMBDA names in scope, with how many times each is bound, so a lookup is one probe
/// instead of a scan of every binding for each call.
#[derive(Default)]
struct Bindings {
    stack: Vec<String>,
    counts: std::collections::HashMap<String, usize>,
}

impl Bindings {
    fn len(&self) -> usize {
        self.stack.len()
    }

    fn push(&mut self, name: &str) {
        let key = crate::fold_name(name);
        *self.counts.entry(key.clone()).or_default() += 1;
        self.stack.push(key);
    }

    fn truncate(&mut self, len: usize) {
        while self.stack.len() > len {
            let Some(key) = self.stack.pop() else { break };
            if let Some(n) = self.counts.get_mut(&key) {
                *n -= 1;
                if *n == 0 {
                    self.counts.remove(&key);
                }
            }
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.counts.contains_key(&crate::fold_name(name))
    }
}

fn normalize(
    expr: &mut Expr,
    locale: FormulaLocale,
    known_name: &impl Fn(&str) -> bool,
    bindings: &mut Bindings,
    depth: usize,
    display: bool,
) -> Result<(), ParseError> {
    if depth > parser::MAX_DEPTH {
        return Err(ParseError { msg: "formula is nested too deeply".into(), pos: 0 });
    }
    let bound = |name: &str, bindings: &Bindings| bindings.contains(name) || known_name(name);
    match expr {
        Expr::Bool(value) if display => {
            let (t, f) = locale.boolean_aliases();
            let alias = if *value { t } else { f };
            if !bound(alias, bindings) {
                *expr = Expr::Name(alias.into());
            }
        }
        Expr::Name(name) if !display && !bound(name, bindings) => {
            if let Some(value) = boolean_alias(name, locale) {
                *expr = Expr::Bool(value);
            }
        }
        // `LET` and `LAMBDA` are language constructs, not functions the user calls: files, APIs
        // and other locales always spell them canonically, so display keeps the wrapper as it is,
        // exactly like a defined name keeps a localized call site canonical.
        Expr::Call(name, args) if name == "LET" && args.len() >= 3 && !args.len().is_multiple_of(2) => {
            let saved = bindings.len();
            if let Some((body, pairs)) = args.split_last_mut() {
                for pair in pairs.chunks_mut(2) {
                    if let [declaration, value] = pair {
                        // The new name is not in scope in its own value expression.
                        normalize(value, locale, known_name, bindings, depth + 1, display)?;
                        if let Expr::Name(name) = declaration {
                            bindings.push(name);
                        }
                    }
                }
                normalize(body, locale, known_name, bindings, depth + 1, display)?;
            }
            bindings.truncate(saved);
        }
        Expr::Call(name, args) if name == "LAMBDA" => {
            let saved = bindings.len();
            if let Some((body, params)) = args.split_last_mut() {
                for param in params {
                    if let Expr::Name(name) = param {
                        bindings.push(name);
                    }
                }
                normalize(body, locale, known_name, bindings, depth + 1, display)?;
            }
            bindings.truncate(saved);
        }
        Expr::Call(name, args) => {
            let alias = if display { locale.function_name(name) } else { locale.canonical_name(name) };
            if !bound(name, bindings) && (!display || !bound(alias, bindings)) {
                *name = alias.to_string();
            }
            for arg in args {
                normalize(arg, locale, known_name, bindings, depth + 1, display)?;
            }
        }
        Expr::Invoke(callee, args) => {
            normalize(callee, locale, known_name, bindings, depth + 1, display)?;
            for arg in args {
                normalize(arg, locale, known_name, bindings, depth + 1, display)?;
            }
        }
        Expr::Unary(_, child) | Expr::Paren(child) => normalize(child, locale, known_name, bindings, depth + 1, display)?,
        Expr::Binary(..) => {
            // Follow the left spine of a flat chain (A1+A2+…) in a loop: it is not nesting.
            // Each call leaves `bindings` as it found them, so the order does not matter.
            let mut node = expr;
            while let Expr::Binary(_, left, right) = node {
                normalize(right, locale, known_name, bindings, depth + 1, display)?;
                node = left;
            }
            normalize(node, locale, known_name, bindings, depth, display)?;
        }
        Expr::Array(rows) if display => {
            for row in rows {
                for child in row {
                    normalize(child, locale, known_name, bindings, depth + 1, display)?;
                }
            }
        }
        // Array elements have already been parsed as literals. Sheet/structured references
        // contain user-defined labels and must not be translated.
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn display_falls_back_to_canonical_names_past_the_limit() {
        // СУММ is four characters and SUM is three, so the localized display of a formula of
        // short Russian-named calls grows past MAX_FORMULA_LEN (1,100 `SUM(1)+` calls: 7,699
        // canonical characters, 8,799 displayed). The UI commits what it shows, so the display
        // falls back to the plain canonical text — which every locale parser reads.
        let canonical = format!("SUM(1){}", "+SUM(1)".repeat(1_100 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, canonical);
        // The canonical form itself parses in every locale, so the UI can commit the display.
        assert!(parse_input(&shown, FormulaLocale::En, |_| false).is_ok());
        // A shorter formula stays fully localized: the fallback is only for what the localized
        // spelling would push past the limit.
        let shorter = format!("SUM(1){}", "+SUM(1)".repeat(1_000 - 1));
        let shown = print_input(&crate::parse(&shorter).unwrap(), FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.starts_with("СУММ(1)+СУММ"));
        assert!(shown.chars().count() <= parser::MAX_FORMULA_LEN);
    }

    #[test]
    fn display_falls_back_for_long_argument_lists_and_reparses() {
        // `SUM(1,2)` chains that fit canonically (7,999 characters) grow past the limit when
        // localized (8,999 displayed as `СУММ(1;2)`). The fallback prints the plain canonical
        // text — canonical names and separators — which every locale parser reads.
        let canonical = format!("SUM(1,2){}", "+SUM(1,2)".repeat(888 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, canonical);
        assert!(parse_input(&shown, FormulaLocale::En, |_| false).is_ok());
    }

    #[test]
    fn display_of_long_arrays_keeps_locale_separators() {
        // Arrays print with the locale separators (`\` between columns, `;` between rows),
        // one character for one, so a formula of short localized calls and big arrays stays
        // inside the limit fully localized; the displayed text parses back as the same arrays.
        let canonical = format!("SUM(1){}", "+{1,2;3,4}".repeat(819 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.starts_with(r"СУММ(1)+{1\2;3\4}"), "{}", &shown[..shown.len().min(48)]);
        assert!(shown.chars().count() <= parser::MAX_FORMULA_LEN);
        assert!(parse_input(&shown, FormulaLocale::Ru, |_| false).is_ok());
    }

    #[test]
    fn display_of_long_boolean_chains_falls_back_and_reparses() {
        // `ИСТИНА` is six characters and `TRUE` is four, so a chain of booleans printed with
        // canonical spellings grows past the limit when localized; the display falls back so
        // the committed text parses back to the same expression.
        let canonical = format!("TRUE{}", "+TRUE".repeat(1_400 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, canonical);
        // Committed as-is, the canonical chain parses back to the same booleans.
        let reparsed = parse_input(&shown, FormulaLocale::En, |_| false).unwrap();
        assert_eq!(crate::print(&reparsed), canonical);
        // A shorter chain stays localized.
        let shorter = format!("TRUE{}", "+TRUE".repeat(1_000 - 1));
        let shown = print_input(&crate::parse(&shorter).unwrap(), FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.starts_with("ИСТИНА+ИСТИНА"));
    }

    #[test]
    fn display_keeps_localization_for_let_bound_names() {
        // A `LET`-bound name is not a function call: `normalize` keeps the binding `COUNT` and
        // the `LAMBDA` parameter `x` canonical, and every reference to them stays canonical too.
        // A growth estimate that counted every canonical name (each COUNT would grow to `СЧЁТ`)
        // would fall back here at 8,129 characters and cost the localization for nothing, because
        // the display that is really printed stays inside the limit (7,232 characters).
        let body = format!("SUM(1){}", "+COUNT(1)".repeat(900));
        let canonical = format!("LET(COUNT,LAMBDA(x,x),{body})");
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        // The unbound SUM calls are translated (СУММ); the LET/LAMBDA wrappers, the
        // binding, the parameter and the references to `COUNT` all stay canonical.
        assert!(shown.starts_with("LET(COUNT;LAMBDA(x;x);СУММ(1)+COUNT(1)"), "{}", &shown[..shown.len().min(64)]);
        assert!(shown.chars().count() <= parser::MAX_FORMULA_LEN);
        assert!(parse_input(&shown, FormulaLocale::Ru, |_| false).is_ok());
    }

    #[test]
    fn input_canonicalizing_past_the_limit_is_rejected() {
        // Short Russian names pass the typed-length gate but canonicalize past MAX_FORMULA_LEN
        // (1,000 `СЧЁТ(1)+` calls: 7,999 typed characters, 8,999 canonical — the parser itself
        // still accepts the typed text). The engine bounds the canonical text, so entry fails
        // with the limit error instead of storing a formula the evaluator would later refuse
        // with a name error.
        let localized = format!("СЧЁТ(1){}", "+СЧЁТ(1)".repeat(1_000 - 1));
        assert!(localized.chars().count() < parser::MAX_FORMULA_LEN);
        let err = parse_input(&localized, FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("longer than"), "{err}");
        // The same entry below the canonical limit (900 calls) still parses.
        let ok = format!("СЧЁТ(1){}", "+СЧЁТ(1)".repeat(900 - 1));
        assert!(parse_input(&ok, FormulaLocale::Ru, |_| false).is_ok());
    }
}
