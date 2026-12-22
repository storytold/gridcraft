# VBA embedded charts — v47

Continuação da v46 verificada, em 10/12/2026. Esta entrega abre o bloco de gráficos do modelo Excel; não declara o modelo Excel completo. Runtime/checkpoint **22**; o interpretador lê estados 15–22. Instale host, CLI, interpretador e broker da mesma entrega.

| Objeto | Superfície implementada |
|---|---|
| Worksheet.ChartObjects / ChartObjects | Add(Left,Top,Width,Height), Item por posição/nome, Count, For Each, Delete de todos, Parent/Application |
| ChartObject | Name, Index, Left/Top/Width/Height, TopLeftCell/BottomRightCell, Chart, Delete, Parent/Application |
| Chart | SetSourceData(Source,PlotBy), ChartType, PlotBy, HasTitle/ChartTitle, HasLegend/Legend, SeriesCollection, Delete, Parent/Application |
| ChartTitle / Legend | Text/Caption do título; Position da legenda; Delete; Parent/Application |
| SeriesCollection | NewSeries, Item por posição/nome, Count, For Each, Parent/Application |
| Series | Name, Index, Values/XValues por Range ou vetor, ChartType, AxisGroup, Delete, Parent/Application |

Os gráficos são os mesmos objetos que o GridCraft renderiza e grava em DrawingML. Não há gráfico simulado separado. Values/XValues preservam referências ao Range: alterar as células altera os dados; arrays produzem fontes constantes. A atribuição de uma função que devolve Series resolve o receptor uma vez. CallByName acessa a superfície nativa existente. PlotBy aceita xlRows/xlColumns; a omissão usa xlColumns neste bloco. Os tipos comuns de coluna, barra, linha, pizza, rosca, área, dispersão, bolha e radar têm constantes e mapeamento explícito. Alterar o tipo de uma série numa coleção cria o combo nativo quando necessário.

Cada Chart e Series recebeu uma identidade de sessão independente da posição e do id de desenho. Exclusão/recriação e SetSourceData não fazem referências antigas apontarem para objetos novos. Undo conserva identidades; importação de arquivo cria identidades novas. Worksheet.Move mantém referências guardadas, inclusive entre workbooks e chamadas. A cópia/materialização de conteúdo usa identidades novas. Os nomes dos contêineres passam a ser preservados no XML do desenho, inclusive caracteres escapados.

Índices e enums retornam Long; flags de título/legenda retornam Boolean.

As operações respeitam o escopo de workbook, a proteção da aba, grupos de Undo e rollback de macros. Os limites de transferência v42 continuam: colisão de nome de aba com metadados exige resolução antes de Move/Copy. Não foi ampliado esse contrato.

Há sugestões de membros e assinaturas no editor para a superfície implementada. O build Windows verifica a compilação da UI; não foi executada a suíte gráfica de UI nativa nesta máquina.

Validação nativa: **927 testes aprovados** — 295 unitários e 7 integrações do interpretador; 118 VBA do host, incluindo sete casos novos; 15 backend de arquivos; 30 bridge; 37 modelo; 61 gráficos; 364 XLSX. Uma fixture auxiliar de subprocesso de arquivos fica ignorada. O exemplo foi renderizado em primitivas/SVG, salvo como XLSM, reaberto e executado novamente no GridCraft. Consulte VALIDATION-v47.md para comandos, limites e falhas intermediárias.

Entrega fechada em 11/12/2026. Os quatro executáveis foram recompilados para Windows x64 em release, otimização 3 e LTO desativado. PE/imports e hashes foram conferidos. Usam-se egui/fontes de sistema. Não houve execução nativa Windows.

## Exemplo e continuidade

samples/Charts-v47-Demo.xlsm inclui Charts47.Main, que recria seu gráfico e pode ser executada novamente. samples/Charts-v47-Demo.svg é a saída do renderer nativo. O código original está em gridcraft/examples/vba/charts_v47/ChartsDemo.bas. A geração é reproduzida pelo primeiro teste charts_v47 com GRIDCRAFT_V47_DEMO_DIR definido. RESUME-v47.json guarda o ponto exato de continuação.

## Limites e próximo bloco

- Até 1.024 gráficos por aba no adaptador, 255 séries por gráfico e 100 mil pontos/células por fonte; texto agregado e retornos limitados. Vetores aceitam uma dimensão ou uma linha/coluna em duas dimensões. Não há fontes mistas, multiárea, externas ou entre workbooks.
- Series.Name aceita literal ou referência escalar A1; fórmulas de nome arbitrárias/R1C1 ainda não foram ampliadas. Series.Formula/BubbleSizes e formatação detalhada seguem pendentes. Alguns tipos modernos que já existem no modelo nativo ainda não têm mapeamento VBA de leitura/escrita.
- Charts/abas exclusivas de gráfico, ActiveChart/Activate/Select, ChartWizard, SeriesCollection.Add/Extend, eixos, pontos/rótulos, Format/ChartArea/PlotArea, cópia/clipboard, exportação e impressão específica por objeto VBA ainda não estão cobertos. Métodos ausentes retornam erro; não são stubs de sucesso.
- PivotCharts podem ser lidos/identificados e apagados como objetos, mas as demais operações de edição são recusadas neste bloco. O bloco VBA de PivotCaches/PivotTables é o próximo a implementar; o núcleo nativo de tabelas dinâmicas já existente não significa que sua API VBA esteja pronta.
- Ainda há Names/Hyperlinks/QueryTables/conexões avançados, mais PageSetup/driver e eventos/janelas/transferências além do escopo anterior.
- Não houve execução nativa Windows, comparação diferencial no Microsoft Excel, COM real ou impressora física nesta frente. As lacunas de linguagem/COM da v46 continuam registradas; esta entrega não as declara encerradas.

Contratos públicos consultados: Microsoft Learn para ChartObjects.Add, Worksheet.ChartObjects, ChartObject, Chart.SetSourceData, ChartTitle, SeriesCollection.NewSeries e Series.Values/XValues/Name. Links completos em gridcraft/docs/vba-charts-v47.md. Nenhum código interno, amostra ou arte do Office foi usado.

## Referências Microsoft

- https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.chartobjects
- https://learn.microsoft.com/en-us/office/vba/api/excel.chartobjects.add
- https://learn.microsoft.com/en-us/office/vba/api/excel.chartobject
- https://learn.microsoft.com/en-us/office/vba/api/excel.chart.setsourcedata
- https://learn.microsoft.com/en-us/office/vba/api/excel.charttitle(object)
- https://learn.microsoft.com/en-us/office/vba/api/excel.seriescollection.newseries
- https://learn.microsoft.com/en-us/office/vba/api/excel.series.values
- https://learn.microsoft.com/en-us/office/vba/api/excel.series.xvalues
- https://learn.microsoft.com/en-us/office/vba/api/excel.series.name
