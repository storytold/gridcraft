# GridCraft VBA v31 — objetos Excel

2026-12-02. Incremento sobre a v30 salva. Use host e interpretador juntos:
checkpoint **14**, documentEvents **2**, debugger **4**, UserForms **14**.
O estado da v30/checkpoint 13 é recusado; o projeto VBA e suas fontes permanecem
nos arquivos. Feche o aplicativo antes de substituir os executáveis.

## Entregue

| Área | Comportamento implementado |
|---|---|
| Application | Union e Intersect com 2–30 Range, parâmetros nomeados Arg1…Arg30, argumentos de várias áreas, Nothing quando não há interseção; planilhas diferentes causam erro |
| Range | Referências separadas por vírgula, inclusive nomes de abas com vírgula/apóstrofo; regiões sobrepostas normalizadas sem contar/escrever células duplicadas; nomes definidos resolvidos pelo escopo da aba e depois pelo workbook |
| Endereços | Address/AddressLocal com RowAbsolute, ColumnAbsolute, xlA1/xlR1C1, External e RelativeTo; linhas/colunas inteiras; opções validadas também em várias áreas |
| Várias áreas | Offset/Resize/EntireRow/EntireColumn preservam todas as áreas; Font e Interior aplicam escrita a todas, inclusive após restaurar o runtime; leituras entre áreas diferentes retornam Null; Sum/Count/CountA/agregadores anteriores visitam todas as áreas |
| Names | Application.Names, Workbook.Names e Worksheet.Names; Count, Item/índice padrão, Add e For Each; workbook inclui nomes locais qualificados, worksheet lista seus nomes locais |
| Name | Name, RefersTo, RefersToRange, Visible, Comment, Delete e Parent/Application; alterar RefersTo, Visible ou Comment passa pelo workbook; nomes são gravados/reabertos em XLSM e participam de Undo/rollback |
| Filtros | Worksheet.AutoFilter; AutoFilter.Range/Filters/FilterMode/ShowAllData/ApplyFilter; Filters.Count/Item/For Each; Filter.On/Criteria1/Criteria2/Operator; critérios de lista retornam um array VBA |
| Worksheet | ShowAllData e AutoFilterMode=False, inclusive em aba inativa, sem trocar a seleção; limpar/reaplicar filtro agora respeita a aba indicada ao comando |
| Editor | Membros, retorno das coleções e ajuda de assinatura dos métodos novos, sem executar getters |

Operações que exigem uma área (Copy/Cut/PasteSpecial, Sort, Insert/Delete,
AutoFilter, Select, Find e SpecialCells) recusam um intervalo com várias áreas.
Antes algumas atingiam apenas a primeira área, silenciosamente. Acesso a Value,
Formula e Rows/Columns continua com a semântica da primeira área. For Each percorre
as células de todas as áreas; Item/Cells com índice usa a primeira como origem.

A álgebra não expande uma coluna inteira em um milhão de objetos. Ela limita o
resultado a 4.096 áreas e o trabalho a um milhão de comparações/subdivisões.
O layout/ordem das áreas normalizadas não é uma garantia de igualdade com Excel.
Textos de referência/fórmulas e comentários têm limites; nomes e respostas também
são limitados. Referências recursivas de nomes param após 16 níveis. Nomes internos
de configuração/runtime são reservados e não aparecem na coleção VBA.

## Limites explícitos

Esta entrega fecha esse conjunto do núcleo; não é o modelo inteiro do Excel.

- Um workbook alvo por execução. Workbooks.Open/Add, operações entre workbooks,
  cópia/movimentação de abas para um novo workbook continuam fora do contrato.
- Name.Name é leitura; não há renomeação de Name por VBA. Identificadores são
  vinculados por escopo/nome: não há identidade própria para acompanhar renomeação
  externa nem distinguir exclusão/recriação com o mesmo nome.
- RefersToRange resolve referências A1 e nomes que levam a essas referências.
  Fórmulas que calculam referências, referências externas, R1C1 em Names.Add,
  MacroType 1/2, categorias e localizações alternativas são recusadas.
  Nomes relativos seguem o modelo de fórmulas do host; a documentação de Names
  não comprova toda a semântica de referências relativas do Excel.
- Leituras de fonte/preenchimento dentro de uma área seguem o host existente.
  As escritas podem falhar ao atingir uma área protegida; uma falha não tratada
  desfaz o grupo da macro. Métodos VBA não abrem diálogos.
- Os objetos de filtro cobrem o AutoFilter da planilha, não ListObjects/tabelas.
  Criteria1/2 de cores, ícones e filtros dinâmicos não são expostos como se fossem
  critérios textuais; a leitura indisponível causa erro. Agrupamentos de datas,
  SubField e VisibleDropDown por campo continuam fora do contrato v29.
- Charts/ChartObjects, PivotTables, ListObjects, Names avançados, Hyperlinks,
  Borders, PageSetup e impressão VBA não estão completos. Os limites das APIs
  v29 de busca, ordenação, cópia e proteção continuam em vigor.
- Não houve aceitação em Excel nem execução nativa Windows neste ambiente.

## Referências públicas

Implementação original a partir do código do projeto e contratos públicos:

- https://learn.microsoft.com/office/vba/api/excel.application.union
- https://learn.microsoft.com/office/vba/api/excel.application.intersect
- https://learn.microsoft.com/office/vba/api/excel.range.address
- https://learn.microsoft.com/office/vba/api/excel.names.add
- https://learn.microsoft.com/office/vba/api/excel.filters
- https://learn.microsoft.com/office/vba/api/excel.worksheet.showalldata

Consulte VALIDATION-v31.md para os testes efetivamente executados nesta revisão.
