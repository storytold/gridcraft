# VBA v28 — mesclagem e alinhamento de Range

Atualizado em 2026-12-02 (America/Sao_Paulo). Base: pacote v27 Single.

Este incremento expõe comandos existentes do GridCraft no modelo Excel do
craft-vba. Não altera as regras de sufixos/DefType da linguagem e mantém
checkpoint 12, debugger 4 e UserForms 14. Host e interpretador precisam ser
recompilados juntos. As validações atuais estão em `VALIDATION.md`, na raiz do pacote.

## Contrato implementado

| Membro VBA | Comportamento |
|---|---|
| `Range.Merge [Across]` | Padrão False: um retângulo; True: uma mesclagem por linha. Aceita argumento posicional ou `Across:=`, sem distinguir maiúsculas. |
| `Range.UnMerge` | Remove as mesclagens que intersectam o intervalo, inclusive quando chamado em uma célula interna. |
| `Range.MergeArea` | Somente leitura e somente em célula única; retorna o Range mesclado ou a própria célula. Pode encadear `.Address`, `.Cells` e `.Parent`. |
| `Range.MergeCells` | Leitura/gravação. True se todo o intervalo está dentro da mesma mesclagem; False sem mesclagens; Null quando mistura estados ou abrange mesclagens distintas. Atribuir True chama Merge; False chama UnMerge. |
| `Range.WrapText` | Leitura/gravação booleana; leitura mista retorna Null. Usa `home.wrapText` com `on` explícito. |
| `Range.HorizontalAlignment` | Leitura/gravação das oito opções de XlHAlign; leitura mista retorna Null. |
| `Range.VerticalAlignment` | Leitura/gravação das cinco opções de XlVAlign; leitura mista retorna Null. |

| Horizontal | Valor | Vertical | Valor |
|---|---:|---|---:|
| General | 1 | Top | -4160 |
| Left | -4131 | Center | -4108 |
| Center | -4108 | Bottom | -4107 |
| Right | -4152 | Justify | -4130 |
| Fill | 5 | Distributed | -4117 |
| Justify | -4130 | | |
| CenterAcrossSelection | 7 | | |
| Distributed | -4117 | | |

O interpretador resolve os nomes `xlCenter`, `xlTop`, etc. e os correspondentes
`xlHAlign*`/`xlVAlign*`. Atribuições repetidas mantêm o valor: o caminho usa um
patch de alinhamento em `home.formatCells`, pois o botão horizontal da interface
alterna o estado ao ser clicado novamente. Os demais campos do estilo são
preservados. O editor oferece os novos membros, encadeia MergeArea como Range
e mostra a assinatura de Merge com o parâmetro opcional Across.

## Integração e integridade

- Merge comum preserva apenas a célula superior esquerda; Across preserva a
  primeira célula de cada linha. Os conteúdos descartados incluem fórmulas.
- O cache de valores simples e fórmulas é invalidado antes da mesclagem. Uma
  leitura posterior não pode devolver o valor que foi apagado.
- Os comandos existentes continuam responsáveis pelo recálculo e pelo Undo.
  Uma macro continua sendo um grupo; erro não tratado restaura a operação.
- Merge/UnMerge são recusados em planilha protegida, inclusive em células
  vazias: alterações apenas nos metadados escapariam da guarda por conteúdo.
- Formatação respeita a permissão de formatação de células da planilha.
- As novas mutações são síncronas no comando VBA para que `On Error` receba
  falhas do host no ponto da chamada/atribuição.
- Merge que descarta conteúdo gera descritor Change; mesclagem sem descarte,
  UnMerge e alinhamento não geram Change de conteúdo.
- Nenhuma dessas chamadas abre diálogo. Dados descartados por Merge podem ser
  recuperados pelo Undo do GridCraft.

## Limites e trabalho seguinte

As novas mutações e leituras de estilos aceitam até 1.000.000 células por
operação. Esse limite é validado antes de alterar o host. MergeArea exige uma
célula; argumentos desconhecidos de Merge resultam em erro 448; excesso ou
duplicação de argumentos resulta em 450; alinhamento inválido ou intervalo
inválido para MergeArea resulta em 1004; atribuir Null resulta em 94.

Leitura de metadados de mesclagem percorre os retângulos armazenados, sem
materializar todas as células. A altura automática de texto e as interações
com mesclagens preexistentes usam o comportamento dos comandos do GridCraft;
não foram comparadas visualmente com Excel. Este incremento não representa
conformidade completa do modelo Excel, seleção ou eventos.

Continuam pendentes `Range.Copy/Cut/Find/Sort/AutoFilter`, inserção/exclusão,
dimensões/AutoFit, CurrentRegion/SpecialCells, mais WorksheetFunction e o ciclo
completo de Workbook/Worksheet. Próxima etapa sugerida: Find/FindNext com
opções explícitas e Sort/AutoFilter integrados aos comandos existentes.

## Referências públicas

- [Range.Merge](https://learn.microsoft.com/en-us/office/vba/api/excel.range.merge)
- [Range.MergeArea](https://learn.microsoft.com/en-us/office/vba/api/excel.range.mergearea)
- [MergeCells, contrato de três estados](https://learn.microsoft.com/en-us/previous-versions/office/developer/office-2003/aa206522(v=office.11))
- [Range.WrapText](https://learn.microsoft.com/en-us/office/vba/api/excel.range.wraptext)
- [XlHAlign](https://learn.microsoft.com/en-us/office/vba/api/excel.xlhalign)
- [XlVAlign](https://learn.microsoft.com/en-us/office/vba/api/excel.xlvalign)
