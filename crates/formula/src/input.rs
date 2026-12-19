//! Localized aliases accepted at user-entry boundaries; file syntax stays English.

use crate::{Expr, ParseError, parser};
use gridcraft_core::CellError;

/// Formula-entry syntax selected by the interface language. Other interface languages
/// currently use the canonical English function table until a translation table is supplied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FormulaLocale {
    #[default]
    En,
    Es,
    Ru,
    Pl,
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
mod pl;

impl FormulaLocale {
    /// `(English, localized)` function names; functions not listed keep their English name.
    pub fn aliases(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::En => &[],
            Self::Es => SPANISH,
            Self::Ru => RUSSIAN,
            Self::Pl => pl::FUNCTIONS,
        }
    }
    /// Localized error values, shown and accepted (Spanish keeps the English spellings).
    fn error_names(self) -> &'static [(CellError, &'static str)] {
        if self == Self::Pl { pl::ERRORS } else { &[] }
    }
    fn table_items(self) -> &'static [(&'static str, &'static str)] {
        if self == Self::Pl { pl::TABLE_ITEMS } else { &[] }
    }
    pub fn error_name(self, error: CellError) -> &'static str {
        self.error_names().iter().find(|(e, _)| *e == error).map(|(_, local)| *local).unwrap_or(error.as_str())
    }
    /// The error literal `src` starts with in this locale and its length in chars. English
    /// spellings stay accepted, as English function names do.
    pub fn error_prefix(self, src: &str) -> Option<(CellError, usize)> {
        let aliases = if self == Self::Pl { pl::ERROR_ALIASES } else { &[] };
        let localized = aliases.iter().chain(self.error_names()).map(|(e, t)| (*e, *t));
        localized.chain(CellError::ALL.iter().map(|e| (*e, e.as_str()))).find_map(|(e, t)| {
            let len = t.chars().count();
            let head: String = src.chars().take(len).collect();
            crate::same_name(&head, t).then_some((e, len))
        })
    }
    /// Converts the inside of a structured reference (`#Dane`, `[#Nagłówki];[Kol]`) to canonical
    /// syntax (`display` false) or to this locale: the `#` specifiers and the separator between
    /// bracketed parts. Column names are left alone.
    pub fn table_reference(self, body: &str, display: bool) -> String {
        let items = self.table_items();
        if items.is_empty() {
            return body.to_string();
        }
        let swap = |item: &str| -> Option<&'static str> {
            let item = item.trim();
            items
                .iter()
                .find(|(en, local)| crate::same_name(item, if display { en } else { local }))
                .map(|(en, local)| if display { *local } else { *en })
        };
        if let Some(whole) = swap(body) {
            return whole.to_string();
        }
        let (from, to) = if display { (',', self.list_separator()) } else { (self.list_separator(), ',') };
        // A bare column holding the local separator (`[Kwota;netto]`) gets brackets, or entering
        // it again would split it in two.
        if display && !body.contains('[') && body.contains(to) {
            return match body.strip_prefix('@') {
                Some(column) => format!("@[{column}]"),
                None => format!("[{body}]"),
            };
        }
        let mut out = String::with_capacity(body.len());
        let mut part = String::new();
        let mut depth = 0usize;
        let mut chars = body.chars();
        while let Some(c) = chars.next() {
            match c {
                // `'` escapes the next character in column names.
                '\'' => {
                    let target = if depth > 0 { &mut part } else { &mut out };
                    target.push(c);
                    if let Some(n) = chars.next() {
                        target.push(n);
                    }
                }
                '[' => {
                    depth += 1;
                    if depth == 1 {
                        part.clear();
                    } else {
                        part.push(c);
                    }
                }
                ']' if depth > 0 => {
                    depth -= 1;
                    if depth == 0 {
                        out.push('[');
                        out.push_str(swap(&part).unwrap_or(&part));
                        out.push(']');
                    } else {
                        part.push(c);
                    }
                }
                _ if depth > 0 => part.push(c),
                c if c == from => out.push(to),
                c => out.push(c),
            }
        }
        if depth > 0 {
            // Unbalanced: the parser reports it on the original text.
            return body.to_string();
        }
        out
    }
    /// The localized spellings of TRUE and FALSE (Russian spelling is shared with the parser so
    /// the two agree on one spelling; other locales compare caseless).
    fn boolean_names(self) -> (&'static str, &'static str) {
        match self {
            Self::En => ("TRUE", "FALSE"),
            Self::Es => ("VERDADERO", "FALSO"),
            Self::Ru => (name_true(), name_false()),
            Self::Pl => ("PRAWDA", "FAŁSZ"),
        }
    }
    pub fn list_separator(self) -> char {
        if self == Self::En { ',' } else { ';' }
    }
    pub fn decimal_separator(self) -> char {
        if self == Self::En { '.' } else { ',' }
    }
    pub fn array_column_separator(self) -> char {
        if self == Self::En { ',' } else { '\\' }
    }
    pub fn function_name(self, canonical: &str) -> &str {
        self.aliases().iter().find(|(en, _)| en.eq_ignore_ascii_case(canonical)).map(|(_, local)| *local).unwrap_or(canonical)
    }
    pub fn canonical_name(self, localized: &str) -> &str {
        self.aliases()
            .iter()
            .find(|(_, local)| if self == Self::Ru { eq_ignore_russian(local, localized) } else { crate::same_name(local, localized) })
            .map(|(en, _)| *en)
            .unwrap_or(localized)
    }
}

/// Parses UI input using the selected function table and separators. Existing names and
/// LET/LAMBDA bindings take precedence over aliases. File and API syntax uses [`crate::parse`].
pub fn parse_input(src: &str, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Result<Expr, ParseError> {
    let mut expr = parser::parse_syntax(src, locale)?;
    if locale != FormulaLocale::En {
        normalize(&mut expr, locale, &known_name, &mut Bindings::default(), 0, false)?;
        // The alias pass rewrites localized names to canonical ones, which changes the text
        // length: short Russian names (СУММ -> SUM) make the canonical form shorter, long ones
        // (СЧЁТ -> COUNT, 4 -> 5 characters) make it longer. What the engine stores and bounds
        // by MAX_FORMULA_LEN is the canonical text, so a localized formula inside the limit can
        // still canonicalize past it; Excel reports such an entry as too long rather than
        // storing a formula the evaluator would reject as a name error. The re-measure is on
        // characters, the same contract the parser, the error message and `crate::parse` use, so
        // a canonical text inside the character limit is always accepted regardless of byte size
        // or of how it was typed.
        let canonical = crate::print(&expr);
        if canonical.chars().count() > parser::MAX_FORMULA_LEN {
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
    // Build the localized display and measure the real text — an estimate cannot know which
    // names `normalize` actually translates (a `LET`-bound `COUNT` keeps its name) or how
    // booleans grow. The commit guard in `canonical()` refuses to fold a stored alias-spelled
    // name on edit, so a short formula that shows its localized alias is safe to display as is.
    //
    // When the localized text would not fit, print the canonical spellings with the locale's
    // separators: the UI parses what it displays back through `parse_input` in this same
    // locale, and a canonical `,` is not an argument separator a Russian entry reads. Swapping
    // separators and decimal points is one character for one, so the fallback is exactly as
    // long as the canonical text — which never exceeds the limit, because `parse_input` rejects
    // expressions whose canonical text is too long. Only on this fallback path is the alias
    // conflict reported by `print_canonical` (an unbound name spelled as the locale boolean
    // would be rewritten to the literal `TRUE`/`FALSE` there); a short localized display never
    // hits it.
    let mut localized_expr = expr.clone();
    normalize(&mut localized_expr, locale, &known_name, &mut Bindings::default(), 0, true)?;
    let localized = print_after_normalize(&localized_expr, locale);
    if localized.chars().count() > parser::MAX_FORMULA_LEN {
        // Localize the canonical text with the locale's separators. This fallback must stay
        // round-trippable: structured-reference localization can expand a bare column holding the
        // locale separator (`T[a;b]` -> `T[[a;b]]`), so near the limit the fallback can exceed
        // `MAX_FORMULA_LEN`. We still return it rather than the raw canonical text, because the
        // canonical spelling `T[a;b]` re-enters this locale as two columns and would silently
        // change the reference on commit; returning the protected fallback keeps the reference
        // intact (a commit of an over-limit fallback fails visibly with the length error).
        let plain = print_canonical(expr, locale, &known_name)?;
        return Ok(plain);
    }
    Ok(localized)
}

/// The conflict between a file-stored name and the locale spelling: which boolean alias (`true`
/// for the TRUE alias, `false` for the FALSE alias, `None` for none) the text folds. A plain name
/// the locale reads as its boolean literal is the fold that would turn the stored reference into
/// a boolean; a name the workbook defines keeps its spelling on both sides. File and API syntax can
/// store an unbound alias as a name (`parse` resolves nothing) and the display shows that
/// spelling, so editing the cell re-submits a word the locale reads as the literal, silently
/// turning the reference into a boolean. The UI commit path refuses that fold; it is the same
/// conflict the display fallback reports.
///
/// The entry is parsed in the locale's syntax (which keeps an unbound word the literal would
/// read as a name) and walked with `LET`/`LAMBDA` scope. A string literal or a quoted sheet
/// name is text, never a name; a `LET`/`LAMBDA` parameter bound to the spelling is the language
/// at work, and a `LAMBDA` body or a `LET` value holds an unbound alias just like a bare name.
pub fn folds_unbound_boolean_alias(text: &str, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Option<bool> {
    let (t, f) = locale.boolean_aliases();
    if (t, f) == ("TRUE", "FALSE") {
        return None;
    }
    // Parse the entry in the locale's syntax and walk the expression with `LET`/`LAMBDA` scope:
    // a parameter or a defined name binds, and a `LAMBDA` body or a `LET` value holds an unbound
    // alias just like a bare name. Missing closing parentheses are completed as the commit path
    // reparses them (`parse_closing_parens`), so an unbalanced edit cannot dodge the fold check.
    let body = text.strip_prefix("=").unwrap_or(text);
    let Ok(expr) = parser::parse_closing_parens(body, |t| parser::parse_syntax(t, locale)) else { return None };
    entry_holds_unbound_boolean_alias(&expr, t, f, &mut Vec::new(), &known_name)
}

/// Whether `expr` (already parsed in the locale's syntax) has an unbound name spelled as the
/// locale's boolean, tracking `LET`/`LAMBDA` bindings by scope. Shared by [`folds_unbound_boolean_alias`]
/// and the stored-formula side of the commit guard (via [`expr_holds_unbound_boolean_alias`]
/// over a canonical [`crate::parse`]).
fn entry_holds_unbound_boolean_alias(expr: &Expr, t: &str, f: &str, bindings: &mut Vec<String>, known_name: &impl Fn(&str) -> bool) -> Option<bool> {
    let bound = |name: &str| bindings.iter().any(|b| eq_ignore_russian(b, name)) || known_name(name);
    let is_alias_ref = |n: &str| {
        // A sheet-qualified `Sheet!ИСТИНА` is the name `Sheet!ИСТИНА`, not the literal: like
        // `normalize` and `boolean_alias` (which compare the full name), the `!` keeps it a name,
        // so editing a stored `=Sheet1!ИСТИНА+1` to `=Sheet1!ИСТИНА+2` stays permitted.
        if bound(n) {
            return None;
        }
        if eq_ignore_russian(n, t) {
            Some(true)
        } else if eq_ignore_russian(n, f) {
            Some(false)
        } else {
            None
        }
    };
    match expr {
        Expr::Name(n) => is_alias_ref(n),
        Expr::Unary(_, child) | Expr::Paren(child) => entry_holds_unbound_boolean_alias(child, t, f, bindings, known_name),
        Expr::Binary(_, left, right) => entry_holds_unbound_boolean_alias(left, t, f, bindings, known_name)
            .or_else(|| entry_holds_unbound_boolean_alias(right, t, f, bindings, known_name)),
        Expr::Call(name, args) if name == "LET" && args.len() >= 3 && !args.len().is_multiple_of(2) => {
            let saved = bindings.len();
            let mut holds = None;
            if let Some((body, pairs)) = args.split_last() {
                for pair in pairs.chunks(2) {
                    if let [declaration, value] = pair {
                        // The value is walked like any other expression. In a stored canonical
                        // formula a bare alias here is an unbound name reference, not the TRUE
                        // literal (canonical booleans are TRUE/FALSE), so it is the conflict;
                        // fresh localized input stays safe because the commit guard never looks
                        // at the body without a stored formula already holding the reference.
                        holds = holds.or_else(|| entry_holds_unbound_boolean_alias(value, t, f, bindings, known_name));
                        if let Expr::Name(n) = declaration {
                            bindings.push(n.clone());
                        }
                    }
                }
                holds = holds.or_else(|| entry_holds_unbound_boolean_alias(body, t, f, bindings, known_name));
            }
            bindings.truncate(saved);
            holds
        }
        Expr::Call(name, args) if name == "LAMBDA" => {
            let saved = bindings.len();
            let mut holds = None;
            if let Some((body, params)) = args.split_last() {
                // Only the parameters bind; the body is the same trusted walk as a bare name.
                for p in params {
                    if let Expr::Name(n) = p {
                        bindings.push(n.clone());
                    }
                }
                holds = entry_holds_unbound_boolean_alias(body, t, f, bindings, known_name);
            }
            bindings.truncate(saved);
            holds
        }
        Expr::Invoke(callee, args) => {
            let mut holds = entry_holds_unbound_boolean_alias(callee, t, f, bindings, known_name);
            for a in args {
                holds = holds.or_else(|| entry_holds_unbound_boolean_alias(a, t, f, bindings, known_name));
            }
            holds
        }
        Expr::Call(_, args) => {
            let mut holds = None;
            for a in args {
                holds = holds.or_else(|| entry_holds_unbound_boolean_alias(a, t, f, bindings, known_name));
            }
            holds
        }
        Expr::Array(rows) => {
            let mut holds = None;
            for row in rows {
                for a in row {
                    holds = holds.or_else(|| entry_holds_unbound_boolean_alias(a, t, f, bindings, known_name));
                }
            }
            holds
        }
        _ => None,
    }
}

/// Which boolean alias a canonical expression references as an unbound name (`true`/`false` for
/// the TRUE/FALSE aliases, `None` for none): the stored/reference side of the alias conflict. Parsing the stored formula canonically
/// (rather than lexing it in the locale) reads the argument commas a stored formula holds in
/// any locale, so an edit that re-submits the alias in the locale's separators is still caught.
/// A name the workbook defines, or a LET/LAMBDA parameter binds, is not the conflict.
pub fn expr_holds_unbound_boolean_alias(expr: &Expr, locale: FormulaLocale, known_name: impl Fn(&str) -> bool) -> Option<bool> {
    let (t, f) = locale.boolean_aliases();
    if (t, f) == ("TRUE", "FALSE") {
        return None;
    }
    entry_holds_unbound_boolean_alias(expr, t, f, &mut Vec::new(), &known_name)
}

/// A localized boolean would flip on that reparse (`ИСТИНА` is a plain name in Russian input,
/// not the literal), so a boolean the display translated is rewritten back to its canonical
/// spelling, which every locale lexes as the same literal.
fn print_canonical(expr: &Expr, locale: FormulaLocale, known_name: &impl Fn(&str) -> bool) -> Result<String, ParseError> {
    let mut expr = expr.clone();
    untranslate_booleans(&mut expr, locale, known_name)?;
    Ok(swap_to_locale(&crate::print(&expr), locale))
}

/// Rewrites a boolean the locale spells as an alias (`ИСТИНА` in Russian input) back to the
/// canonical literal, which every locale lexes as the same literal. A scan over the printed
/// text would hit the same spelling inside a string (`"ИСТИНА"`) or a sheet name, where it is
/// text, not the literal. A name the workbook defines (or a `LET`/`LAMBDA` parameter binds)
/// keeps its spelling: it is the reference, not the literal, and `normalize` in display mode
/// spared it for the same reason. An unbound name spelled as the alias (file or API syntax can
/// carry one, and `parse` does not resolve names) has no spelling that survives the commit
/// round trip: the alias re-reads as the boolean, the canonical literal is a boolean too. It
/// is an alias conflict, so report it rather than silently turning the reference into `TRUE`.
fn untranslate_booleans(expr: &mut Expr, locale: FormulaLocale, known_name: &impl Fn(&str) -> bool) -> Result<(), ParseError> {
    let (t, f) = locale.boolean_aliases();
    if (t, f) == ("TRUE", "FALSE") {
        return Ok(());
    }
    fn walk(e: &mut Expr, t: &str, f: &str, bindings: &mut Vec<String>, known_name: &impl Fn(&str) -> bool) -> Result<(), ParseError> {
        let bound = |name: &str| bindings.iter().any(|b| eq_ignore_russian(b, name)) || known_name(name);
        match e {
            Expr::Name(name) if !bound(name) && eq_ignore_russian(name, t) => {
                return Err(ParseError {
                    msg: format!("`{name}` is not a defined name, and {t} input reads it as TRUE; define the name or spell it differently"),
                    pos: 0,
                });
            }
            Expr::Name(name) if !bound(name) && eq_ignore_russian(name, f) => {
                return Err(ParseError {
                    msg: format!("`{name}` is not a defined name, and {f} input reads it as FALSE; define the name or spell it differently"),
                    pos: 0,
                });
            }
            Expr::Unary(_, child) | Expr::Paren(child) => walk(child, t, f, bindings, known_name)?,
            Expr::Binary(_, left, right) => {
                walk(left, t, f, bindings, known_name)?;
                walk(right, t, f, bindings, known_name)?;
            }
            Expr::Call(name, args) if name == "LET" && args.len() >= 3 && !args.len().is_multiple_of(2) => {
                let saved = bindings.len();
                if let Some((body, pairs)) = args.split_last_mut() {
                    for pair in pairs.chunks_mut(2) {
                        if let [declaration, value] = pair {
                            walk(value, t, f, bindings, known_name)?;
                            if let Expr::Name(n) = declaration {
                                bindings.push(n.clone());
                            }
                        }
                    }
                    walk(body, t, f, bindings, known_name)?;
                }
                bindings.truncate(saved);
            }
            Expr::Call(name, args) if name == "LAMBDA" => {
                let saved = bindings.len();
                // Only the last expression is the body; the parameters before it are names to
                // bind and are never visited, or a parameter would report its own conflict.
                if let Some((body, params)) = args.split_last_mut() {
                    for p in params.iter_mut() {
                        if let Expr::Name(n) = p {
                            bindings.push(n.clone());
                        }
                    }
                    walk(body, t, f, bindings, known_name)?;
                }
                bindings.truncate(saved);
            }
            Expr::Invoke(callee, args) => {
                walk(callee, t, f, bindings, known_name)?;
                for a in args.iter_mut() {
                    walk(a, t, f, bindings, known_name)?;
                }
            }
            Expr::Call(_, args) => {
                for a in args.iter_mut() {
                    walk(a, t, f, bindings, known_name)?;
                }
            }
            Expr::Array(rows) => {
                for row in rows.iter_mut() {
                    for a in row.iter_mut() {
                        walk(a, t, f, bindings, known_name)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(expr, t, f, &mut Vec::new(), known_name)
}

/// Rewrites canonical formula text to the locale's input characters, one character for one:
/// the list separator between arguments, the column separator inside array constants, and the
/// decimal point between digits. Quoted text keeps its bytes. A plain scan rather than the
/// tokenizer because canonical text holds spellings a locale lexer reads as other things: a
/// canonical `1.5` lexes as a reference trim (`A1.5!B2`) in Russian input, and a bare `,` as
/// an error. Structured references are the one place a whole token is localized: their body is
/// routed through [`FormulaLocale::table_reference`], exactly like normal (non-fallback) display,
/// so `#` specifiers and the column separator convert and a bare column holding the locale
/// separator is protected, while `"`/`'` inside a column name stay literal.
fn swap_to_locale(canonical: &str, locale: FormulaLocale) -> String {
    let list = locale.list_separator();
    let decimal = locale.decimal_separator();
    if list == ',' && decimal == '.' {
        return canonical.to_string();
    }
    let column = locale.array_column_separator();
    let chars: Vec<char> = canonical.chars().collect();
    let mut out = String::with_capacity(canonical.len());
    let mut i = 0usize;
    let mut array = false;
    // A structured reference (`Table1[[#Headers],[Qty]]`) spells its column separator with `,`
    // in the canonical text regardless of the locale (RU has no table-item catalog, so the
    // localized path also leaves the bracketed body untouched). Track the bracket depth so a
    // comma inside one is not mistaken for an argument separator here.
    let mut brackets = 0usize;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                // A string literal: copy it verbatim, a doubled quote staying inside it.
                let closer = '"';
                out.push(c);
                i += 1;
                loop {
                    if i >= chars.len() {
                        break; // unterminated (the printer never emits this): copy to the end
                    }
                    if chars[i] != closer {
                        out.push(chars[i]);
                        i += 1;
                        continue;
                    }
                    out.push(closer);
                    i += 1;
                    if i < chars.len() && chars[i] == closer {
                        out.push(closer);
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            '\'' => {
                if brackets > 0 {
                    // Inside a structured reference an apostrophe (possibly a `''` escape) is a
                    // column-name character, not a quoted-sheet-name opener: copy it and the
                    // escaped character verbatim without touching bracket depth.
                    out.push(c);
                    i += 1;
                    if i < chars.len() && chars[i] == '\'' {
                        out.push('\'');
                        i += 1;
                    }
                } else {
                    // A quoted sheet name: copy it verbatim, a doubled quote staying inside.
                    let closer = '\'';
                    out.push(c);
                    i += 1;
                    loop {
                        if i >= chars.len() {
                            break;
                        }
                        if chars[i] != closer {
                            out.push(chars[i]);
                            i += 1;
                            continue;
                        }
                        out.push(closer);
                        i += 1;
                        if i < chars.len() && chars[i] == closer {
                            out.push(closer);
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            '[' => {
                // A structured reference: localize its whole inside at once (like the display
                // path) rather than per character. This keeps a column separator that is also
                // the locale's list separator protected for the round trip, converts `#`
                // specifiers, and leaves `"`/`'` column characters literal.
                let (body, after) = structured_ref_body(&chars, i);
                out.push('[');
                out.push_str(&locale.table_reference(&body, true));
                out.push(']');
                i = after;
            }
            ']' => {
                brackets = brackets.saturating_sub(1);
                out.push(c);
                i += 1;
            }
            '{' => {
                // A column name can hold a brace (`T[a{b]`): only toggles array state outside a
                // structured reference, so a brace inside brackets does not misread the next
                // outer argument comma as an array column separator.
                if brackets == 0 {
                    array = true;
                }
                out.push(c);
                i += 1;
            }
            '}' => {
                if brackets == 0 {
                    array = false;
                }
                out.push(c);
                i += 1;
            }
            ',' => {
                // Inside a structured reference the comma is a column separator, which the
                // locale does not respell; only an argument or an array-column comma is swapped.
                out.push(if brackets > 0 {
                    c
                } else if array {
                    column
                } else {
                    list
                });
                i += 1;
            }
            '.' => {
                // A period is respelled to the locale decimal only inside a real numeric literal,
                // which may carry an exponent (`1.5E-10`). It is not a decimal inside a name:
                // `rate1.2`, `ДАННЫЕ1.2` and a dotted `rate.1` may have a letter or a period before
                // the digits, so their periods stay. Walk the literal as digits, optional exponent
                // (e/E, optional sign, digits), and require token boundaries on both sides so
                // `1.2A` never reads as a number. Inside a structured reference brackets already
                // keep the period verbatim.
                let between = i > 0 && i + 1 < chars.len() && chars[i - 1].is_ascii_digit() && chars[i + 1].is_ascii_digit();
                let word_is_number = {
                    let mut lo = i; // the digits to the left of the period
                    while lo > 0 && chars[lo - 1].is_ascii_digit() {
                        lo -= 1;
                    }
                    let left_bound = lo == 0 || !(chars[lo - 1].is_alphanumeric() || chars[lo - 1] == '_' || chars[lo - 1] == '.');
                    let mut ok = left_bound && lo < i;
                    let mut j = i + 1; // digits to the right, then an optional exponent
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    if ok && j < chars.len() && (chars[j] == 'e' || chars[j] == 'E') {
                        let mut m = j + 1;
                        if m < chars.len() && (chars[m] == '+' || chars[m] == '-') {
                            m += 1;
                        }
                        let d0 = m;
                        while m < chars.len() && chars[m].is_ascii_digit() {
                            m += 1;
                        }
                        if m == d0 {
                            ok = false;
                        } else {
                            j = m;
                        }
                    }
                    let right_bound = j >= chars.len() || !(chars[j].is_alphanumeric() || chars[j] == '_');
                    ok && right_bound && j > i + 1
                };
                out.push(if brackets > 0 || !(between && word_is_number) { c } else { decimal });
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// The text between a `[` at `open` and its matching `]`, and the index just past the `]`. Tracks
/// nested `[[` and treats an apostrophe as escaping the next character (so `']` stays inside), the
/// same rule `table_reference` uses for column names. The body is what the locale localizes.
fn structured_ref_body(chars: &[char], open: usize) -> (String, usize) {
    let mut body = String::new();
    let mut depth = 1usize;
    let mut i = open + 1;
    while i < chars.len() {
        match chars[i] {
            '\'' => {
                body.push(chars[i]);
                i += 1;
                if i < chars.len() {
                    body.push(chars[i]);
                    i += 1;
                }
            }
            '[' => {
                depth += 1;
                body.push(chars[i]);
                i += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (body, i + 1);
                }
                body.push(chars[i]);
                i += 1;
            }
            _ => {
                body.push(chars[i]);
                i += 1;
            }
        }
    }
    (body, chars.len())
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
            Tok::Error(e) => out.push_str(locale.error_name(e)),
            Tok::Struct(body) => {
                out.push('[');
                out.push_str(&locale.table_reference(&body, true));
                out.push(']');
            }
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

/// Whether `name` spells the locale's `TRUE`/`FALSE` literal (Russian compares like Excel:
/// caseless, `ё` as `е`; other locales compare caseless).
pub(crate) fn boolean_alias(name: &str, locale: FormulaLocale) -> Option<bool> {
    // The parser only routes non-English locales here; English spellings are lexed as Tok::Bool.
    let (t, f) = locale.boolean_names();
    if eq_ignore_russian(name, t) {
        Some(true)
    } else if eq_ignore_russian(name, f) {
        Some(false)
    } else {
        None
    }
}

impl FormulaLocale {
    /// The locale's `TRUE`/`FALSE` literals, for displaying a boolean as a name. Delegates to
    /// [`Self::boolean_names`] so every locale (including Polish) is covered by one source.
    pub(crate) fn boolean_aliases(self) -> (&'static str, &'static str) {
        self.boolean_names()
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
            let (truth, falsity) = locale.boolean_names();
            let alias = if *value { truth } else { falsity };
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

    // The locale catalog is private to this module, so the tests look the aliases up in it
    // instead of repeating the table — a renamed alias breaks the test that checks it.
    fn ru(canonical: &str) -> &'static str {
        RUSSIAN.iter().find(|(en, _)| *en == canonical).map(|(_, ru)| *ru).unwrap()
    }

    #[test]
    fn display_falls_back_to_canonical_names_past_the_limit() {
        // СУММ is four characters and SUM is three, so the localized display of a formula of
        // short Russian-named calls grows past MAX_FORMULA_LEN (1,100 `SUM(1)+` calls: 7,699
        // canonical characters, 8,799 displayed). The UI commits what it shows and parses it
        // back in this locale, so the display falls back to canonical names with the locale's
        // separators (this formula has no argument lists, so the text is the canonical one).
        let canonical = format!("SUM(1){}", "+SUM(1)".repeat(1_100 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, canonical);
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), canonical);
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
        // localized (8,999 displayed as `СУММ(1;2)`). The fallback keeps the canonical names
        // but prints the locale's separators — a canonical `,` is not an argument separator a
        // Russian entry reads — and the shown text reparses in Russian to the same expression.
        let canonical = format!("SUM(1,2){}", "+SUM(1,2)".repeat(888 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, canonical.replace(",", ";"));
        assert!(shown.chars().count() <= parser::MAX_FORMULA_LEN);
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), canonical);
        // The swap rewrites only the separators: decimal points between digits and text inside
        // quotes stay as they are, and the locale's array characters replace the canonical ones
        // inside array constants (display_of_long_arrays_keeps_locale_separators shows them on
        // the localized path; the fallback path reaches the same characters). A formula short
        // enough to stay localized keeps decimals and strings untouched too.
        let expr = crate::parse("SUM(1.5,2.25)+CONCAT(\"a,b;c\",\"x\")").unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, "СУММ(1,5;2,25)+СЦЕП(\"a,b;c\";\"x\")");
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), crate::print(&expr));
        // Forced past the limit of the localized display (899 two-argument `СУММ` calls show
        // as 8,989 characters of 8,090 canonical ones), a formula prints canonical with the
        // locale characters: the canonical argument comma becomes the locale's semicolon — a
        // ru entry does not read `,` as an argument separator — while the number keeps its
        // decimal point, which the ru lexer reads as the same number it typed. The shown text
        // reparses in Russian to the same expression.
        let canonical = format!("SUM(1,2){}", "+SUM(1,2)".repeat(898));
        let expr = crate::parse(&canonical).unwrap();
        let localized_len = format!("СУММ(1;2){}", "+СУММ(1;2)".repeat(898)).chars().count();
        assert!(localized_len > parser::MAX_FORMULA_LEN, "{localized_len}");
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.starts_with("SUM(1;2)+"), "{shown}");
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), canonical);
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
        // `ИСТИНА` is six characters and `TRUE` is four, so a boolean chain grows past the
        // limit when localized. The fallback keeps the canonical literal — a displayed `ИСТИНА`
        // would commit as a plain name and flip the value — and reparses in Russian as the
        // same booleans.
        let canonical = format!("TRUE{}", "+TRUE".repeat(1_400 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, canonical);
        let reparsed = parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap();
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

    #[test]
    fn multibyte_input_under_the_byte_bound_is_checked_after_canonicalizing() {
        // The parser accepts a formula on its character count, and every bound on the
        // stored text is in bytes. A chain of 1,023 `СЧЁТ(1)+` calls is 8,183
        // characters — inside the limit the parser checks — but 12,275 typed bytes, and
        // it canonicalizes to 9,206 ASCII bytes past the same limit. The alias pass
        // re-measures the canonical text, so this entry is rejected with the limit error
        // instead of storing text the evaluator would refuse later.
        let localized = format!("СЧЁТ(1){}", "+СЧЁТ(1)".repeat(1_023 - 1));
        assert_eq!(localized.chars().count(), 8_183);
        assert_eq!(localized.len(), 12_275);
        let err = parse_input(&localized, FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("longer than"), "{err}");
    }

    #[test]
    fn number_rewriting_never_canonicalizes_past_the_limit() {
        // `print` renders a number that does not round-trip as a plain decimal in scientific
        // form, and the exponent carries a sign the typed text does not: each of the two
        // tails below is `1E+307` printed from the five typed characters `1E307`. The base is
        // a chain of `1+` additions that prints back exactly as typed, so the canonical text
        // is two characters longer than the typed text — under the bound the parser checks on
        // its input, past the bound on what the engine stores. Only the re-measure of the
        // printed text — which the trailing digit triggers — sees the difference; a gate on
        // the typed length would let the entry through with a formula the engine would not
        // hold.
        let typed = "1+".repeat((parser::MAX_FORMULA_LEN - 11) / 2) + "1E307+1E307";
        assert!(typed.chars().count() <= parser::MAX_FORMULA_LEN);
        let printed = crate::print(&crate::parse(&typed).unwrap());
        assert!(printed.ends_with("+1E+307+1E+307"), "{printed}");
        assert!(printed.chars().count() > parser::MAX_FORMULA_LEN);
        let err = parse_input(&typed, FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("longer than"), "{err}");
        // The same chain with a tail that prints back as typed parses.
        let inside = "1+".repeat((parser::MAX_FORMULA_LEN - 5) / 2) + "1+1";
        assert!(parse_input(&inside, FormulaLocale::Ru, |_| false).is_ok());
        // A name the table does not hold prints back as typed (`СУМММЕТР` keeps `СУММ` only as
        // a prefix), so it is not rewritten to something longer and stays inside the limit.
        let not_a_name = format!("{}МЕТР1", ru("SUM"));
        assert!(parse_input(&not_a_name, FormulaLocale::Ru, |_| false).is_ok());
    }

    #[test]
    fn locale_fallback_keeps_structured_reference_parts_verbatim() {
        // The fallback respells separators in the canonical text, but never ones that belong to
        // an argument or array. Structured references are localized like the display path (their
        // body goes through `table_reference`): a column name that holds a digit-period
        // (`Table1[rate1.2]`) keeps its `.`, the `#` specifier and column separator convert for
        // the locales that have a table-item catalog (Pl), and locales without one (Es, Ru) keep
        // the body verbatim. (CR: the earlier character scan couldn't localize a bare column
        // holding the locale separator.)
        assert_eq!(swap_to_locale("Table1[rate1.2]", FormulaLocale::Es), "Table1[rate1.2]");
        assert_eq!(swap_to_locale("Table1[[#Headers],[Qty]]", FormulaLocale::Es), "Table1[[#Headers],[Qty]]");
        assert_eq!(swap_to_locale("Table1[[#Headers],[Qty]]", FormulaLocale::Pl), "Table1[[#Nagłówki];[Qty]]");
        // A bare column holding the locale list separator gets brackets so it round-trips as one
        // column rather than splitting on re-entry (`T[a;b]` -> `T[[a;b]]`).
        assert_eq!(swap_to_locale("SUM(T[a;b],1)", FormulaLocale::Pl), "SUM(T[[a;b]];1)");
        // Argument separators and numbers outside brackets still swap for the locale, including
        // exponent form (`1.5E-10` -> `1,5E-10`), which the lexer reads as the same number.
        assert_eq!(swap_to_locale("SUM(1.5,2.25)", FormulaLocale::Es), "SUM(1,5;2,25)");
        assert_eq!(swap_to_locale("SUM(1.5E-10,2)", FormulaLocale::Es), "SUM(1,5E-10;2)");
        // A defined name whose spelling holds a digit-period (`rate1.2`) is not a number either:
        // its period is respelled only when the whole word is a numeric literal. Cyrillic names
        // (`ДАННЫЕ1.2`) behave the same.
        assert_eq!(swap_to_locale("SUM(rate1.2,1.5)", FormulaLocale::Es), "SUM(rate1.2;1,5)");
        // A Cyrillic name with a digit-period is protected the same way in a decimal-comma locale.
        assert_eq!(swap_to_locale("SUM(ДАННЫЕ1.2,1.5)", FormulaLocale::Es), "SUM(ДАННЫЕ1.2;1,5)");
        // Russian now also uses ',' for decimals (and ';' for lists), like Es/Pl: a period outside
        // brackets swaps to the locale decimal there too, and brackets still stay whole.
        assert_eq!(swap_to_locale("SUM(1.5,2.25)", FormulaLocale::Ru), "SUM(1,5;2,25)");
        assert_eq!(swap_to_locale("Table1[[#Headers],[Qty]]", FormulaLocale::Ru), "Table1[[#Headers],[Qty]]");
        // A brace inside a structured-reference column is column content (a `[[a{b],1]` body),
        // so it is consumed by the structured-reference path, not array state.
        assert_eq!(swap_to_locale("SUM(T[a{b],1)", FormulaLocale::Es), "SUM(T[a{b];1)");
        // An apostrophe inside a structured-reference column escapes the next character, so a `']`
        // stays inside the column and the outer comma becomes the list separator.
        assert_eq!(swap_to_locale("SUM(T[a']b],1)", FormulaLocale::Es), "SUM(T[a']b];1)");
        // A dotted name (`rate.1.2`) keeps every period; the second one is not a decimal.
        assert_eq!(swap_to_locale("SUM(rate.1.2,1.5)", FormulaLocale::Es), "SUM(rate.1.2;1,5)");
    }

    #[test]
    fn canonical_character_bound_does_not_depend_on_a_trailing_digit() {
        // A canonical text under the character limit is accepted even when its byte size is
        // over `MAX_FORMULA_LEN` and it ends in a digit. The stored text is bounded by
        // characters (the parser's, the error's and `crate::parse`'s contract); whether the
        // entry happens to end in a digit must not change the outcome. This is the regression
        // CR found: the old rule keyed the re-measure off a trailing digit, so a 4,109-character
        // formula (8,209 bytes) ending in `1` was rejected while the same text without the digit
        // passed. `ПРИВЕТ1` is a name the catalog does not hold, so it prints back as typed.
        let known = format!("=ПРИВЕТ1{}", "+ПРИВЕТ1".repeat(600));
        assert!(known.chars().count() < parser::MAX_FORMULA_LEN, "{} chars", known.chars().count());
        assert!(known.len() > parser::MAX_FORMULA_LEN, "{} bytes", known.len());
        assert!(known.ends_with('1'));
        let parsed = parse_input(&known, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(crate::print(&parsed), known.trim_start_matches('='));
    }

    #[test]
    fn fallback_display_keeps_quoted_text_as_typed() {
        // The fallback prints canonical text through a character scan, and quoted text is
        // what the scan must not touch: `a,b` inside a string is content, not an argument
        // list, and `ИСТИНА` inside a string is text, not the boolean. Forced past the limit,
        // the strings and the quoted sheet name print as they were typed and the whole text
        // reparses in Russian to the same expression.
        let chain = "+SUM(1)".repeat(1_100 - 1);
        let canonical = format!("SUM(1){chain}+CONCAT(\"a,b\",1)");
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.contains("a,b"), "{shown}");
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), canonical);
        // A string that spells a boolean stays text: rewriting it would flip a value into a
        // literal on the next edit.
        let chain = "+TRUE".repeat(1_400 - 1);
        let bool_text = format!("TRUE{chain}+CONCAT(\"ИСТИНА\",1)");
        let shown = print_input(&crate::parse(&bool_text).unwrap(), FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.contains("\"ИСТИНА\""), "{shown}");
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), bool_text);
        // A sheet name holding the canonical separators keeps its quotes and its characters.
        let canonical = format!("SUM(1){chain2}+'Лист,1'!A1", chain2 = "+SUM(1)".repeat(1_100 - 1));
        let shown = print_input(&crate::parse(&canonical).unwrap(), FormulaLocale::Ru, |_| false).unwrap();
        assert!(shown.contains("'Лист,1'!A1"), "{shown}");
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap()), canonical);
    }

    #[test]
    fn fallback_display_canonicalizes_a_bare_boolean_alias() {
        // `TRUE` prints as the six-character alias `ИСТИНА`, so a boolean chain grows past
        // the limit on the way to the display; the fallback must keep the canonical literal,
        // because a Russian entry reads a shown `ИСТИНА` back as a plain (undefined) name —
        // committing it would silently turn the value into a #NAME error.
        let canonical = format!("TRUE{}", "+TRUE".repeat(1_400 - 1));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert!(!shown.contains("ИСТИНА"), "{shown}");
        assert_eq!(shown, canonical);
        let reparsed = parse_input(&shown, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(crate::print(&reparsed), canonical);
    }
    #[test]
    fn fallback_display_keeps_a_defined_name_spelled_as_a_boolean() {
        // A workbook can define a name `ИСТИНА`; that reference is not the literal, and the
        // parser keeps it a name (as does display: normalize only shows the alias where no
        // name is bound). The fallback must print it back as the name — rewriting it to TRUE
        // would commit a boolean where the workbook held a reference.
        fn defined(name: &str) -> bool {
            name == "ИСТИНА"
        }
        let known = defined;
        let canonical = format!("ИСТИНА{}", "+SUM(1)".repeat(1_100));
        let expr = crate::parse(&canonical).unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, known).unwrap();
        let reparsed = parse_input(&shown, FormulaLocale::Ru, known).unwrap();
        assert_eq!(crate::print(&reparsed), canonical);
        // A LET-bound parameter spelled as the alias keeps its name in the fallback too, in
        // the reference inside the body and not only in the declaration: the body is the long
        // part here, so the fallback prints the reference and it must survive the reparse.
        let known = |_: &str| false;
        let body = format!("ИСТИНА{}", "+SUM(1)".repeat(1_100));
        let formula = format!("LET(ИСТИНА,1,{body})");
        let shown = print_input(&crate::parse(&formula).unwrap(), FormulaLocale::Ru, known).unwrap();
        // The printed reference keeps the alias spelling, not the canonical literal.
        assert!(shown.contains("ИСТИНА") && !shown.contains("TRUE"), "{shown}");
        assert_eq!(crate::print(&parse_input(&shown, FormulaLocale::Ru, known).unwrap()), formula);
    }

    #[test]
    fn a_short_unbound_boolean_alias_displays_without_an_error() {
        // A short stored formula whose unbound name is spelled as the locale boolean shows its
        // localized alias (`ИСТИНА`), because the display fits and the commit guard refuses the
        // fold on edit. The alias-conflict error is reserved for the long-form fallback, where
        // the canonical spelling would rewrite the reference to `TRUE`. (Reported by review.)
        let expr = crate::parse("ИСТИНА+1").unwrap();
        let shown = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap();
        assert_eq!(shown, "ИСТИНА+1");
        // (Committing this displayed text back over the stored cell is refused by the UI guard
        // `canonical()` → `folds_unbound_boolean_alias`, which is tested in formula_locale.rs; at
        // this lib level `parse_input` still reads the unbound alias as the boolean, as it should.)
        // A long formula that must fall back still reports the conflict rather than rewriting
        // the unbound reference to `TRUE`: canonical 7,706 chars, localized 8,806 > the limit.
        let long = format!("ИСТИНА{}", "+SUM(1)".repeat(1_100));
        let expr = crate::parse(&long).unwrap();
        let err = print_input(&expr, FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("not a defined name"), "{err}");
    }

    #[test]
    fn the_commit_guard_finds_only_plain_names_of_the_alias() {
        // The guard is the input side of the same conflict: a plain name the locale reads
        // as the boolean, while a fold the expression language makes of the same word is
        // what the user typed. A string literal or a quoted sheet name is text, and a
        // LET/LAMBDA name is bound by the entry.
        let ru = |text: &str| folds_unbound_boolean_alias(text, FormulaLocale::Ru, |_| false);
        // A plain reference is the conflict; the engine itself reads it as #NAME?.
        assert!(ru("=ИСТИНА+1").is_some());
        assert!(ru("ЕСЛИ(ИСТИНА;1;2)").is_some());
        // CR: an unbound alias in a LAMBDA body is the conflict — the parameters bind, the
        // body (the last argument) is walked the same as a bare name.
        assert!(ru("=LAMBDA(x;ИСТИНА+2)").is_some());
        assert!(ru("=LAMBDA(x;ИСТИНА)").is_some());
        // A defined name or a table is safe on both sides.
        assert!(folds_unbound_boolean_alias("=ИСТИНА+1", FormulaLocale::Ru, |n| n == "ИСТИНА").is_none());
        // A LET/LAMBDA parameter bound to the spelling is the language at work.
        assert!(ru("=LAMBDA(ИСТИНА;ИСТИНА+2)").is_none());
        // A LET parameter bound to the spelling is the language at work, and a LET
        // declaration is bound; a bare alias in a LET value is the same unbound reference as
        // a bare name (in a stored canonical formula it was never the TRUE literal).
        assert!(ru("=LET(ИСТИНА;1;ИСТИНА+2)").is_none());
        assert!(ru("=LET(x;ИСТИНА;x+1)").is_some());
        // CR: an unbalanced edit (missing closing parenthesis) is completed the same way the
        // commit path reparses it, so it cannot dodge the fold check.
        assert!(ru("=LET(x;ИСТИНА;x+2").is_some());
        assert!(ru("=LAMBDA(ИСТИНА;1;ИСТИНА+2)").is_none());
        // A call whose name is the alias lexes as a function, not a name.
        assert!(ru("=ИСТИНА(2)").is_none());
        // Text holds the same letters without being the literal.
        assert!(ru("=\"ИСТИНА\"").is_none());
        // A sheet-qualified alias names the sheet, not the literal: the full name `Sheet!ИСТИНА`
        // is a name reference (the parser merges `Sheet!` into the name), so editing a stored
        // `=Sheet1!ИСТИНА+1` to `=Sheet1!ИСТИНА+2` stays permitted and is not folded.
        assert!(ru("=ИСТИНА!ИСТИНА").is_none());
        assert!(ru("=Sheet1!ИСТИНА+1").is_none());
        // English has no alias to fold.
        assert!(folds_unbound_boolean_alias("=TRUE+1", FormulaLocale::En, |_| false).is_none());
        // The canonical side of the guard (stored-formula check) keeps the same scope over a
        // canonical expression: its arguments hold canonical commas, and a LAMBDA body carries
        // the conflict while a LET/LAMBDA-bound spelling is safe.
        assert!(expr_holds_unbound_boolean_alias(&crate::parse("LET(ИСТИНА,1,ИСТИНА+1)").unwrap(), FormulaLocale::Ru, |_| false).is_none());
        assert!(expr_holds_unbound_boolean_alias(&crate::parse("LAMBDA(x,ИСТИНА+1)").unwrap(), FormulaLocale::Ru, |_| false).is_some());
        assert!(expr_holds_unbound_boolean_alias(&crate::parse("ИСТИНА+1").unwrap(), FormulaLocale::Ru, |_| false).is_some());
        assert!(expr_holds_unbound_boolean_alias(&crate::parse("ИСТИНА+1").unwrap(), FormulaLocale::Ru, |n| n == "ИСТИНА").is_none());
        // A bare alias in a stored LET value is an unbound name reference, not the literal.
        assert!(expr_holds_unbound_boolean_alias(&crate::parse("LET(x,ИСТИНА,x+1)").unwrap(), FormulaLocale::Ru, |_| false).is_some());
        assert!(expr_holds_unbound_boolean_alias(&crate::parse("LET(x,ИСТИНА,x+1)").unwrap(), FormulaLocale::Ru, |n| n == "ИСТИНА").is_none());
    }

    #[test]
    fn fallback_display_reports_an_unbound_boolean_alias() {
        // `parse` (file/API syntax) resolves nothing, so an unbound name spelled as the RU
        // boolean can reach the fallback. Neither spelling round-trips there: the alias
        // re-reads as the boolean and the canonical literal is a boolean too. Report the
        // conflict instead of silently turning the reference into TRUE; the caller keeps
        // the stored text rather than committing a changed formula.
        let long_body = format!("ИСТИНА{}", "+SUM(1)".repeat(1_100));
        let err = print_input(&crate::parse(&long_body).unwrap(), FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("ИСТИНА") && err.msg.contains("TRUE"), "{err}");
        // A name bound the other way stays intact: the workbook defines it (folded case
        // and ё/е like the parser), so printing it as a name is safe.
        let defined = print_input(&crate::parse(&long_body).unwrap(), FormulaLocale::Ru, |n| n.to_lowercase() == "истина");
        assert!(defined.is_ok(), "{defined:?}");
        // A LAMBDA binds its parameters and its body is the last expression: an alias the
        // parameters cover stays a name, and an unbound alias in the body is the same
        // conflict the call paths report.
        let bound = format!("LAMBDA({ist},1,{ist})", ist = "ИСТИНА");
        assert!(print_input(&crate::parse(&bound).unwrap(), FormulaLocale::Ru, |_| false).is_ok());
        let unbound = format!("LAMBDA(x,1,{ist}{tail})", ist = "ИСТИНА", tail = "+SUM(1)".repeat(1_100));
        let err = print_input(&crate::parse(&unbound).unwrap(), FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("TRUE"), "{err}");
        // The callee of an invocation is an expression too: `(ИСТИНА)(…)` parses to
        // `Invoke(Name("ИСТИНА"), …)`, and an unbound alias there is the same conflict.
        let invoked = format!("({ist})(1){tail}", ist = "ИСТИНА", tail = "+SUM(1)".repeat(1_168));
        let err = print_input(&crate::parse(&invoked).unwrap(), FormulaLocale::Ru, |_| false).unwrap_err();
        assert!(err.msg.contains("TRUE"), "{err}");
    }
}
