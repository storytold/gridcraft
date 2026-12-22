# Objetos Excel: tabelas — v32

Implementação incremental sobre a v31. Data: 2026-12-02.

| Objeto | Contrato implementado |
|---|---|
| Worksheet.ListObjects | Count, Item por índice/nome, Add, For Each |
| ListObject | Name/DisplayName, Range, DataBodyRange, HeaderRowRange, TotalsRowRange, ListRows, ListColumns, AutoFilter, Index, SourceType, TableStyle, ShowTotals, ShowAutoFilter, sinalizadores de estilo, Resize, Delete, Unlist |
| ListRows / ListColumns | Count, Item, Add, For Each |
| ListRow | Index, Range, Delete |
| ListColumn | Name, Index, Range, DataBodyRange, TotalsRowRange, TotalsCalculation, Delete |
| AutoFilter / Filters / Filter | Range, FilterMode, Filters, Count, Item, For Each, Criteria1/2, Operator, On, ShowAllData, ApplyFilter |
| Range.ListObject | Tabela que contém o intervalo; Nothing quando não há uma |

`Add` aceita xlSrcRange e Source como Range da mesma aba. xlYes usa a primeira
linha como cabeçalho; xlNo insere cabeçalhos; xlGuess usa a heurística do host.
Argumentos nomeados e posicionais são aceitos. Source omitido usa a região atual
na seleção da aba ativa, ou A1 na aba inativa. Destination é ignorado para
xlSrcRange. LinkSource fornecido e fontes externas são recusados.

`ListRows.Add` aceita Position e AlwaysInsert (padrão True). False permite
expandir sobre a linha vazia imediatamente abaixo, preservando as células mais
abaixo. Dados, comentários e hyperlinks impedem que uma linha ocupada seja
absorvida. Interseções com mesclas e outras tabelas são recusadas. Adição/exclusão
de colunas desloca células à direita/esquerda na altura da tabela.

A tabela tem identidade de execução independente de nome e do id numérico XLSX.
Renomeações não quebram referências; excluir e recriar com o mesmo nome não
reativa referências antigas. Coleções acompanham a tabela. Referências de linhas
são invalidadas em alterações de estrutura; referências de colunas/filtros após
alteração na quantidade de colunas. Obtenha o membro novamente nesses casos.
Colunas continuam válidas após adicionar linhas e mostrar totais. Estados VBA
conservam esses objetos entre execuções enquanto o documento continua aberto.

Mutação usa os comandos nativos do GridCraft. Erros capturados por On Error
revertem operações parciais; erro não capturado reverte a macro; Undo agrupa a
macro. Abas inativas são editadas sem trocar seleção/aba ativa. Alterações de
conteúdo geram Change; consultas, nome/estilo e Unlist não geram Change.
Metadados de tabelas são preservados ao salvar/reabrir XLSM. Identidades de
execução são novas após reabrir; não fazem parte do conteúdo do arquivo.

Limites explícitos desta versão:

- Modelo Excel ainda parcial. Não inclui múltiplos Workbooks, QueryTable,
  conexões, XML/SharePoint, Publish, refresh externo, Sort como objeto, Slicers,
  Charts/PivotTables completos, impressão VBA ou acesso estruturado via
  `Range("Tabela[Coluna]")`. Use ListColumns(...).DataBodyRange. Fórmulas
  estruturadas do motor existente continuam funcionando e acompanham nomes.
- Uma região com critérios ativos por aba. Filtrar outra região é recusado
  enquanto a primeira estiver ativa, evitando perder os critérios existentes.
  O intervalo de filtro exclui a linha de totais.
- ShowHeaders pode ser consultado e receber o valor atual; mudar sua visibilidade
  é recusado. Renomear/filtrar tabelas importadas sem cabeçalho é recusado.
- Resize mantém a célula superior esquerda. Oculte os totais antes de redimensionar.
  Reduzir a área não apaga células que saem da tabela.
- Excluir a última coluna, ou a última linha de tabela sem cabeçalho, é recusado;
  use Delete na tabela. Delete limpa o conteúdo; Unlist preserva as células.
- TotalsCalculation: None, Average, Count, CountNums, Max, Min, Sum, StdDev, Var.
  Custom pode ser lido, mas atribuição de cálculo personalizado é recusada.
- Estilos internos Light1–21, Medium1–28, Dark1–11, com as paletas originais do
  GridCraft. Outros estilos não são aceitos por Add/TableStyle.
- Escritas em abas protegidas são recusadas. Mutações: até 100.000 células;
  coleção: até 4.096 tabelas; metadados: até 8 MiB. Enumeração: até 100.000 membros.

O editor oferece autocompletar e assinaturas para as novas coleções e membros.
Host e interpretador devem ser atualizados juntos: runtime checkpoint 15;
UserForms 14, eventos de documento 2, depurador 4.

Exemplo original: samples/TablesV32Demo.bas e samples/Tables-v32-Demo.xlsm.
Validações e limitações do ambiente: VALIDATION-v32.md.
