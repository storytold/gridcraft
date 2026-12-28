# GridCraft VBA v58 — regras avançadas e formas básicas

Base: v57, núcleo 0.20.0, runtime/checkpoint 22. Fontes: recompilar o aplicativo e o
interpretador juntos. Não é um instalador Windows. A execução de macros continua
em processo separado, com as políticas existentes de autorização e proteção.

## Usar

Em uma pasta de trabalho nova, abra Automatizar → VBA, crie um módulo e cole
`validation/v58/Advanced58.bas`. Execute `Exemplo`. As colunas A:F mostram seis
famílias de regras e uma caixa de texto aparece ao lado. O exemplo substitui as
regras em A1:F8 e cria uma caixa nova a cada execução. É conteúdo original do
projeto, sem rede nem arquivos de terceiros.

## Novos objetos VBA

| Objeto | Superfície desta entrega |
| --- | --- |
| FormatConditions | AddTop10, AddAboveAverage, AddUniqueValues, AddColorScale(2 ou 3), AddDatabar, AddIconSetCondition |
| Top10 | Rank (1–1000, ou 1–100 em Percent), Percent, TopBottom, estilo diferencial |
| AboveAverage | AboveBelow, NumStdDev (1–3), estilo diferencial |
| UniqueValues | DupeUnique, estilo diferencial preservado ao alternar entre únicos e duplicados |
| ColorScale | ColorScaleCriteria, Item/índice padrão/Count/For Each; critérios com Type, Value e FormatColor |
| Databar | MinPoint/MaxPoint.Modify, BarColor, ShowValue, BarFillType sólido/gradiente |
| IconSetCondition | IconCriteria, Item/índice padrão/Count/For Each, Type/Value, ReverseOrder e ShowIconOnly |
| Borders condicionais | Laterais xlEdgeLeft/Top/Bottom/Right, Item/índice padrão/Count/For Each, LineStyle, Weight, Color e ColorIndex; atribuições à coleção aplicam às quatro laterais |
| Worksheet.Shapes | Item por índice ou alias, índice padrão, Count, For Each, Parent e Application |
| Shape | AddShape pela coleção: retângulo, retângulo arredondado, oval e triângulo; AddTextbox horizontal; Delete, ID, alias Name, Left/Top/Width/Height/Rotation |
| Formatação de Shape | Fill.ForeColor.RGB, Fill.Visible, Line.ForeColor.RGB, Line.Visible, Line.Weight; TextFrame.Characters.Text para o texto inteiro |

As regras novas expõem os membros comuns de prioridade, exclusão e AppliesTo da
v57. `Modify` genérico continua restrito às regras clássicas: os objetos avançados
usam suas propriedades específicas. StopIfTrue não pode ser atribuído em escalas,
barras e conjuntos de ícones. Regras avançadas novas começam com StopIfTrue=False.

TypeName distingue os objetos avançados. Checkpoints mantêm regra, critério,
cor, borda, forma e objetos de formatação aninhados. Tipos e assinaturas novos são
expostos no IntelliSense, mantendo a análise local sem executar macros.

## Referências e arquivos

As formas ganham uma identidade interna independente do índice e do ID do desenho.
Não é conteúdo JSON/OOXML. Desfazer restaura identidades; formas removidas não passam
a apontar para formas novas. Movimento de planilha por VBA conserva a identidade;
cópia cria outra identidade. Cópias nativas que dupliquem identidades são recusadas
como referências ambíguas, em vez de alterar o primeiro objeto encontrado.

Os estilos e regras continuam no modelo nativo e no gravador XLSM existente. A
execução com erro não tratado reverte a macro, e uma execução bem-sucedida integra
suas alterações em um desfazer. Atualize os dois binários juntos: manter o número de
checkpoint não implica que a v57 compreenda os novos objetos da v58.

## Limites explícitos

- Shapes cobre a coleção nativa de formas geométricas, não a coleção completa do
  Excel que também reúne imagens, gráficos, controles e grupos. Esses objetos não
  entram em Count nem For Each. Criação de imagens, linhas, agrupamento, ZOrder,
  hyperlinks/OnAction, seleção, texto parcial e fontes de texto continuam pendentes.
- Name de Shape é um alias somente leitura, `Shape <ID nativo>`, usado na consulta
  por texto. Não importa nem altera o nome original do DrawingML. Após reabrir ou
  transferir desenhos, os IDs/aliases podem mudar; referências VBA não sobrevivem
  ao fechamento do aplicativo. Use índices ou consulte a coleção novamente.
- O conjunto de ícones criado é 3TrafficLights1. Seleção via Workbook.IconSets,
  ícones personalizados e operador estritamente maior ainda não estão expostos.
  O primeiro critério é somente leitura. A leitura de Operator retorna
  xlGreaterEqual; outro operador retorna erro.
- Cores novas usam RGB/ColorIndex. ThemeColor/TintAndShade, diagonais e bordas
  internas condicionais, demais propriedades de Databar e múltiplas áreas em
  ModifyAppliesToRange permanecem pendentes. Tipos automáticos 6/7 de limiar não
  são mapeados silenciosamente para mínimo/máximo.
- Ao trocar Type de um critério, o limiar usa seu valor numérico anterior quando
  aplicável, zero quando não há número, e `=0` ao mudar para fórmula. Altere Value
  em seguida. MinPoint/MaxPoint.Modify permite definir tipo e valor numa operação.
- NumStdDev define a quantidade e ativa comparação por desvio padrão; AboveBelow
  para médias simples limpa o desvio. O modelo nativo não guarda um desvio inativo.
- Limites herdados de formatação condicional: 4096 regras/planilha, 1024 áreas/regra,
  8192 bytes/fórmula. Shapes: 1024 formas, 65536 bytes/texto; coordenadas finitas e
  limitadas, dimensões positivas. As propriedades não expostas retornam erro.
- Windows/Excel interativos e equivalência integral com a API do Excel não são
  estabelecidos pelos testes Linux. Veja as [instruções de teste](vba-test-resources.md) e o [registro de verificação](vba-verification-2026-12-27.md).

## Referências públicas de comportamento

Implementação original baseada no modelo do GridCraft e nas páginas públicas:

- https://learn.microsoft.com/en-us/office/vba/api/excel.formatconditions.addtop10
- https://learn.microsoft.com/en-us/office/vba/api/excel.top10
- https://learn.microsoft.com/en-us/office/vba/api/excel.aboveaverage
- https://learn.microsoft.com/en-us/office/vba/api/excel.databar
- https://learn.microsoft.com/en-us/office/vba/api/excel.colorscalecriterion
- https://learn.microsoft.com/en-us/office/vba/api/excel.xlconditionvaluetypes
- https://learn.microsoft.com/en-us/office/vba/api/excel.xlabovebelow
- https://learn.microsoft.com/en-us/office/vba/api/excel.shapes.addshape

## Continuidade

A auditoria complementar recomenda priorizar os efeitos reais de Application,
a ampliação de WorksheetFunction e a integração de UDFs/Range. Nomes persistentes
de Shapes, demais desenhos, IconSets, cores de tema, Chart.Axes/Axis, rótulos e
COM/UserForms continuam na fila de funcionalidades. Não reconstruir o editor.

## Auditoria complementar

[A auditoria v58](vba-audit-v58.md) compara o código com a documentação oficial e registra
onze sondas executadas no GridCraft. A implementação v58 não corrige as lacunas de
Application/WorksheetFunction/UDFs encontradas nessa auditoria.
