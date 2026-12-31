# Auditoria VBA: GridCraft versus referência oficial do Excel

Data: 22/12/2026. Base examinada: v57 anexada e os fontes v58 preparados nesta
sessão. Método: leitura dos despachantes e implementações, documentação oficial
Microsoft Learn e sondas executadas no GridCraft. Não foi operada uma instalação
do Excel. Portanto, isto é uma auditoria dirigida de lacunas confirmadas, não uma
certificação exaustiva de cada membro nem um percentual global de compatibilidade.

## A lista antiga já não representa o projeto

| Item da lista antiga | Situação conferida |
| --- | --- |
| PivotTables/PivotCaches | Implementados na v55 e corrigidos na v55.1; ainda são subconjuntos do modelo Excel. |
| Format/Format$ | Ampliados na v54: formatos nomeados, números, datas e texto; personalização NLS e colação continuam parciais. |
| DoEvents | Integração cooperativa com o host desde v52; não é ausência total da função. Não bombeia diretamente a fila Win32 nem permite reentrada arbitrária. |
| Editor VBA | Já modernizado na v56 com abas, depurador e sugestões. Não deve ser reconstruído. |
| Notas, links e validação | Subconjuntos implementados na v56. |
| Formatação condicional | Regras clássicas na v57; regras avançadas e bordas no subconjunto v58. |
| Shapes | Subconjunto geométrico acrescentado na v58; não equivale à coleção completa do Excel. |

## Descobertas reproduzidas nesta sessão

O utilitário original `gridcraft/crates/engine/examples/vba_audit_v58.rs` cria uma
pasta em memória, instala seu próprio módulo, executa o interpretador recompilado e
lê os resultados do motor. Registro: `validation/v58/audit-probes.log`.

| Sonda no GridCraft | Resultado observado | Contrato/diferença |
| --- | --- | --- |
| ScreenUpdating=False, seguido da leitura | TRUE | Setter é aceito sem alterar o estado exposto. No Excel é propriedade booleana de leitura/escrita. [1] |
| DisplayAlerts=False, seguido da leitura | TRUE | Setter é aceito sem implementar a política correspondente. [2] |
| Calculation=-4135 (manual), seguido da leitura | -4105 (automático) | A atribuição não muda o modo de cálculo exposto. [3] |
| StatusBar="Audit status", seguido da leitura | FALSE | O texto não é instalado pela ponte. [4] |
| WorksheetFunction.SumIfs(...) | Erro 438 | O método oficial existe, mas não está exposto na ponte VBA. [5] |
| Range.DisplayFormat.Interior.Color | Erro 438 | Falta o objeto que consulta o estilo visual resultante da formatação condicional. [6] |
| ThisWorkbook.Connections.Count | Erro 438 | A coleção de conexões não está exposta. [7] |
| ActiveSheet.QueryTables.Count | Erro 438 | A coleção de consultas não está exposta. [8] |
| Application.Volatile | Erro 438 | Falta o método associado ao recálculo de UDFs. [9] |
| ThisWorkbook.VBProject.Name | Erro 438 | A automação do projeto/editor não está exposta pelo modelo de objetos. [10] |
| Public Function AuditDouble(n) chamada pela célula =AuditDouble(3) | #NAME? | A linguagem executa funções dentro de macros, mas elas não são registradas como funções da planilha. Não confundir Public Function da linguagem com UDF integrada ao recálculo. [9][31] |

Esses retornos foram medidos no GridCraft. O comportamento de referência foi lido
na documentação pública, sem executar o Excel. O caso VBProject depende também da
política de confiança do Excel; a lacuna aqui é a inexistência da superfície na ponte,
não a proposta de ignorar permissões.

### Por que as propriedades Application merecem prioridade

Em `craft-vba/src/excel.rs`, os getters de ScreenUpdating, DisplayAlerts e Interactive
retornam True, Calculation retorna -4105 e StatusBar retorna False. Seus setters,
junto com CutCopyMode, retornam sucesso sem executar uma alteração. EnableEvents,
por outro lado, tem estado e integração próprios: não deve ser confundido com eles.

Isso deixa algumas macros prosseguirem, mas não reproduz seus efeitos. Para
compatibilidade, é necessário implementar o estado/efeito correspondente ou
estabelecer um contrato explícito de suporte parcial. Esta auditoria não alterou
esses membros; são pendências confirmadas para um próximo bloco.

## Lacunas verificadas no código e confrontadas com a API oficial

| Área | O que existe | O que falta/ampliar | Evidência local |
| --- | --- | --- | --- |
| WorksheetFunction | 17 nomes tratados explicitamente: Sum, Max, Min, Average, Count, CountA, VLookup, HLookup, Match, Index, CountIf, SumIf, IfError, If, Round, RoundUp, RoundDown | Ampliar os métodos oficiais, incluindo SumIfs, CountIfs, SumProduct, Text e XLookup; conferir coerções/erros por método. Ter a função no motor de fórmulas não a expõe automaticamente no VBA. | `craft-vba/src/excel.rs`, `excel/operations.rs`; SumIfs reproduzido. |
| UDFs VBA em células | Function e Public Function no interpretador | Registro no cálculo das células, dependências, retorno de matrizes, recálculo/volatilidade, Caller e fronteira de efeitos permitidos. | Sonda =AuditDouble(3), `calc/src/eval/call.rs`; Application.Volatile ausente. |
| Range | Value/Value2, Formula, formatos, Find/FindNext/FindPrevious, Sort, AutoFilter, SpecialCells, Copy/Cut/PasteSpecial e outras operações | Formula2, FormulaR1C1, AutoFill, TextToColumns, CopyFromRecordset e DisplayFormat não têm despacho correspondente. [6][11–15] | `craft-vba/src/excel.rs`, `excel/operations.rs`; DisplayFormat reproduzido; demais: análise estática. |
| Application | Identidade, planilha/arquivo ativos, EnableEvents, acesso a objetos e funções básicas | Estado real das propriedades acima; OnTime e OnKey não têm despacho correspondente. [16–17] | `craft-vba/src/excel.rs`. |
| Eventos | Eventos de documento e WithEvents com classes do próprio projeto | WithEvents para Application/Chart/QueryTable e fontes COM externas. [18] | `vba/interp/interfaces.rs` rejeita explicitamente fontes host/COM. |
| Gráficos | ChartObjects, Chart, título, legenda básica, SeriesCollection e séries | Axes/Axis, DataLabels/DataLabel, Points, Trendlines, barras de erro, formatação rica, Charts/planilhas de gráfico e ActiveChart na ponte. [19–21] | `excel/charts.rs`: tipos e despachantes existentes. |
| Series | Name, Index, ChartType, AxisGroup, Values e XValues | Propriedades/objetos de pontos, marcadores, rótulos, erros, tendências e formatação. | `excel/charts.rs`, referência oficial de DataLabels/Trendlines. |
| Tabelas dinâmicas | PivotCaches, PivotTables, campos, itens, campos calculados, RefreshAll de pivôs | CreatePivotChart/PivotLayout, coleções avançadas de filtros, SlicerCaches/segmentações e timelines. [22] | `excel/pivots.rs`; não declarar os objetos básicos como ausentes. |
| Dados externos | Camadas próprias de ADO/SQL e preservação de determinados metadados de arquivos | Workbook.Connections, Worksheet.QueryTables, provedores e atualização no modelo Excel. O RefreshAll existente chama o caminho de pivôs, não toda a superfície de consultas/conexões oficial. [7–8][23] | `craft-vba/src/ado.rs`, `excel.rs`, `excel/pivots.rs`; duas coleções reproduzidas. |
| Formatação condicional | Base clássica v57 e subconjunto avançado v58 | Workbook.IconSets, mais propriedades de barras/ícones, ThemeColor/TintAndShade, bordas internas/diagonais, padrões e múltiplas áreas de alteração. [24] | `excel/conditional_formats.rs`, `cmd/vba/conditional_advanced.rs`, contrato v58. |
| Shapes | Retângulos, ovais, triângulos, caixas de texto e propriedades básicas na v58 | Nomes DrawingML persistentes/editáveis, imagens, grupos, ZOrder, seleção, OnAction, texto parcial/fontes e integração da coleção com gráficos/controles. | `excel/shapes.rs`, `cmd/vba/shapes.rs`; limites explícitos no contrato v58. |
| COM | IDispatch para escalares e objetos, CreateObject/GetObject e chamadas dinâmicas no subconjunto autorizado | SAFEARRAY/matrizes, parâmetros COM ByRef, tipos Variant adicionais, eventos/connection points e aceitação com servidores reais. | `apps/com-broker/src/windows.rs`, `craft-vba/src/com.rs`. ByRef da linguagem já existe; o limite é o transporte COM. |
| UserForms | Designer, controles e importação nativa de um subconjunto, incluindo containers | Mais controles/propriedades/eventos, bindings complexos e arquivos .frm/.frx reais. Não há equivalência geral a ActiveX/MSForms. | `oforms/mod.rs`, `oforms/containers.rs`, `userforms.rs`, `vba-bridge/src/forms.rs`. |
| VBIDE | Editor próprio e importação/preservação de módulos | VBProject/VBComponents/CodeModule/References e extensibilidade do editor no modelo VBA. [10] | Coleções não fazem parte de XlObj nem dos despachantes do workbook. |
| Regionalização | Formatos numéricos/data pt-BR e en-US; StrConv tem suporte mais amplo a LCIDs/code pages | Colação regional de Option Compare Text/StrComp/InStr, personalizações NLS e vbUseSystem em datas/Format, calendários e mais perfis de data/número. [25–26] | `vba/regional.rs`, `vba/strings.rs`, `vba/format.rs`, `vba/strconv.rs`. |
| Declare/Windows | LongPtr, LongLong, PtrSafe e assinaturas nativas verificadas | Não é uma FFI geral: registro de seis APIs kernel32, com limites. Outras DLLs, ponteiros/callbacks e ABI geral não estão disponíveis. [27] | `vba/interp/native.rs`. Restrição deliberada de isolamento, não simplesmente um defeito. |
| Strings | Operações Unicode com posições UTF-16 | Corte no meio de par substituto é rejeitado; isso não reproduz toda representação BSTR permitida pelo VBA. | `vba/strings.rs`, função boundary. |
| DoEvents | Flush, eventos pendentes, pausa cooperativa e cancelamento | Comparação de comportamento Windows/COM e fila nativa; não declarar que a função inteira está ausente. [28] | `GridCraft-VBA-v52.md`, interpretador e testes live v52. |

Os 17 nomes de WorksheetFunction não são um percentual: incluem escolhas de
compatibilidade do projeto e não representam um inventário de todos os métodos
oficiais. Também não foi feita uma verificação de cada argumento de cada objeto
marcado como existente. Métodos sem despacho foram identificados por leitura dos
matches e seu fallback de erro, não apenas por uma lista histórica de TODOs.

## Próxima ordem de trabalho, sem otimização de desempenho

1. Tornar reais os controles de Application que hoje apenas aceitam a atribuição.
2. Ampliar WorksheetFunction e ligar funções VBA ao cálculo das células (UDFs), com
   regras de efeitos e dependências explícitas.
3. Completar operações comuns de Range, distinguindo Formula/Formula2 e notações.
4. Axes, rótulos, pontos e tendências de gráficos; depois PivotCharts e filtros.
5. Completar Shapes/formatos e os objetos de dados externos.
6. Eventos externos, COM/SAFEARRAY/ByRef e UserForms avançados.
7. Ampliar testes comparativos regionais e aceitar macros XLSM complexas no Windows.

A execução real com Excel, arquivos representativos e uma matriz de casos por
método/argumento continua necessária antes de estimar percentual de compatibilidade.
Otimização e refatoração de desempenho permanecem fora deste bloco, conforme a
orientação do usuário.

## Reproduzir as sondas

Da raiz dos fontes, depois de compilar o interpretador correspondente:

```bash
export GRIDCRAFT_TEST_VBA="$CARGO_TARGET_DIR/debug/craft-vba"
cargo run --locked --manifest-path gridcraft/Cargo.toml -p gridcraft-engine --example vba_audit_v58
```

As sondas não abrem documentos do usuário, não acessam a rede e não operam o Excel.
A execução aqui usou o target-core-v58 para poder testar o motor enquanto as
bibliotecas gráficas eram compiladas separadamente. Os dados/textos são originais
do projeto, MIT OR Apache-2.0.

## Referências oficiais consultadas

1. https://learn.microsoft.com/en-us/office/vba/api/excel.application.screenupdating
2. https://learn.microsoft.com/en-us/office/vba/api/excel.application.displayalerts
3. https://learn.microsoft.com/en-us/office/vba/api/excel.application.calculation
4. https://learn.microsoft.com/en-us/office/vba/api/excel.application.statusbar
5. https://learn.microsoft.com/en-us/office/vba/api/excel.worksheetfunction.sumifs
6. https://learn.microsoft.com/en-us/office/vba/api/excel.range.displayformat
7. https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.connections
8. https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.querytables
9. https://learn.microsoft.com/en-us/office/vba/api/excel.application.volatile
10. https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/visual-basic-add-in-model-reference
11. https://learn.microsoft.com/en-us/office/vba/api/excel.range.formula2
12. https://learn.microsoft.com/en-us/office/vba/api/excel.range.formular1c1
13. https://learn.microsoft.com/en-us/office/vba/api/excel.range.autofill
14. https://learn.microsoft.com/en-us/office/vba/api/excel.range.texttocolumns
15. https://learn.microsoft.com/en-us/office/vba/api/excel.range.copyfromrecordset
16. https://learn.microsoft.com/en-us/office/vba/api/excel.application.ontime
17. https://learn.microsoft.com/en-us/office/vba/api/excel.application.onkey
18. https://learn.microsoft.com/en-us/office/vba/excel/concepts/events-worksheetfunctions-shapes/using-events-with-the-application-object
19. https://learn.microsoft.com/en-us/office/vba/api/excel.chart.axes
20. https://learn.microsoft.com/en-us/office/vba/api/excel.series.datalabels
21. https://learn.microsoft.com/en-us/office/vba/api/excel.series.trendlines
22. https://learn.microsoft.com/en-us/office/vba/api/excel.pivotcache.createpivotchart
23. https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.refreshall
24. https://learn.microsoft.com/en-us/office/vba/api/excel.formatcolor
25. https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/option-compare-statement
26. https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/format-function-visual-basic-for-applications
27. https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/declare-statement
28. https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/doevents-function
29. https://learn.microsoft.com/en-us/office/vba/api/overview/excel/object-model
30. https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/visual-basic-language-reference

31. https://support.microsoft.com/en-us/excel/create-custom-functions-in-excel
