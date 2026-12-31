# GridCraft VBA v40 — objetos Excel

4 de dezembro de 2026. Continuação direta da v39. Esta entrega fecha o incremento de PageSetup, impressão integrada e paleta personalizada, além de corrigir intervalos de Rows/Columns. O modelo inteiro de objetos Excel continua parcial.

## Entregue

| Área | Comportamento |
|---|---|
| Worksheet.PageSetup | Objeto persistente entre chamadas, com Parent e Application; configuração usa o modelo de impressão nativo |
| Página | Orientation, PaperSize, margens em pontos, PrintArea, PrintTitleRows/Columns, Zoom, FitToPagesWide/Tall, CenterHorizontally/Vertically, PrintGridlines/Headings, Order |
| Cabeçalhos/rodapés | Left/Center/RightHeader e Left/Center/RightFooter, preservando as outras seções e os códigos existentes |
| Conversão | Application.InchesToPoints e CentimetersToPoints; constantes de orientação, papéis comuns e ordem |
| PrintOut | Workbook, Worksheet e Range; From/To, Copies, Preview, ActivePrinter, IgnorePrintAreas e PDF autorizado por PrintToFile/PrToFileName |
| PrintPreview | Abre a prévia do GridCraft com uma cópia do conteúdo no instante da chamada; não envia trabalho à impressora |
| Workbook.Colors | Leitura de uma cor ou array de 56 cores, atribuição individual ou do array inteiro, ResetColors |
| ColorIndex | Font, Interior e Borders conservam o índice: mudar a paleta atualiza a cor exibida; estilos RGB explícitos permanecem explícitos |
| Persistência | Paleta e referências indexed são gravadas no XLSM/XLSX e restauradas; Undo/rollback acompanham as mudanças |
| Rows/Columns | Strings como Rows("2:4") e Columns("A:C"); índices de letras são relativos ao intervalo-base, com checagem dos limites da aba |
| Editor | Descoberta de PageSetup, impressão, paleta e conversões; assinaturas e constantes novas |

As dimensões FitToPages ficam guardadas mesmo com Zoom percentual ativo. Ajustá-las não desativa Zoom automaticamente. Zoom=False ativa as dimensões guardadas. Salvar/reabrir conserva essas opções inativas. From/To filtra páginas impressas preservando a numeração e as variantes de primeira página/paridade do cabeçalho original.

## Integração da impressão

A macro usa a paginação, o renderer PDF e o serviço de impressão já existentes no GridCraft. Cada chamada captura um conteúdo imutável; alterações posteriores da macro não mudam aquele trabalho. A fila só é liberada depois que a macro termina com sucesso. Erro não tratado descarta os trabalhos e arquivos PDF pendentes. Foram limitados a oito trabalhos e 32 MiB por transação, 16 MiB por PDF, 999 cópias e ao limite nativo de 2.000 páginas de layout.

Na interface, o envio passa pelo mesmo worker e pelas configurações de impressora/duplex/tons de cinza de File > Print. Trabalhos consecutivos aguardam a conclusão do worker, e falhas chegam à mensagem normal do aplicativo. A macro confirma o enfileiramento; isso não é confirmação de papel impresso. É necessário selecionar uma impressora disponível antes de PrintOut físico. Serviços do aplicativo são definidos pelo host; o workbook não pode habilitá-los.

O CLI não finge imprimir: sem serviço gráfico, PrintOut físico/PrintPreview falha. PrintToFile usa somente PDF, exige PrToFileName com extensão .pdf e o arquivo explicitamente autorizado por vba.files. A prévia não pode ser combinada com PrintToFile. A saída PDF e os trabalhos externos não são desfeitos por Undo depois de concluídos, como os outros efeitos de arquivo do projeto.

## Checkpoint e exemplo

O runtime usa checkpoint **20**, necessário para PageSetup. O interpretador continua importando os formatos 15–19 aceitos anteriormente; tags novas são recusadas nesses formatos. Atualize todos os executáveis juntos. O pacote inclui interpretador, teste nativo, GUI, CLI e broker recompilados.

Use o [módulo VBA](../examples/vba/objects_v40/ObjectsDemo.bas) em um arquivo de teste.
Antes de chamar `Pdf`, substitua a string literal `GRIDCRAFT_OBJECTS_PDF_PATH`
em `PrToFileName` por um caminho descartável com extensão `.pdf`. O VBA não
expande esse marcador como variável de ambiente. Prepare o arquivo e conceda a
autorização de escrita normal de `vba.files` para esse mesmo caminho. Execute
`Setup` na planilha de teste antes de conferir o layout com `Pdf` ou `Preview`.
Confira os caminhos e autorize apenas arquivos descartáveis antes da execução.
Para repetir a regressão automatizada, configure [os recursos](vba-test-resources.md)
e use `GRIDCRAFT_VBA_TEST_FILTER=live_v40` no grupo de testes do engine.
Esta árvore contém o código de demonstração. Os arquivos gerados e o gerador histórico não estão incluídos.

## Validação

Passaram **826 testes selecionados**, em grupos distintos: 282 unitários e 7 integrações do interpretador, 92 testes VBA do host, 5 do backend de arquivos, 27 da ponte, 34 do renderer de impressão, 364 de XLSX e 15 da interface/editor (1 da fila e 14 do editor). O núcleo VBA/ponte/arquivos soma 413. Demonstração, leitura visual e diagnóstico de seleção de página são verificações adicionais, fora dessa soma.

Rustfmt e Clippy do interpretador passaram; Clippy do engine (lib, sem dependências) passou. Foram mantidas as duas supressões já existentes para chunks_exact_to_as_chunks e needless_range_loop do Rust 1.100. Logs em validation/v40. O teste da ponte usa uma thread para evitar o conflito observado de arquivo temporário em execução concorrente; não houve alteração de produção para encobrir essa falha.

O XLSM foi executado, salvo, reaberto e executado novamente pelo CLI real. Foram conferidos XML de paleta/estilos, valores, metadados de página e bytes PDF. Um teste confirma que a macro com falha não substitui o PDF existente. A fila da interface foi exercitada com um serviço simulado, incluindo dois trabalhos e erro de spooler. A prévia foi renderizada offscreen e inspecionada visualmente. A regressão inicial de Columns("A:C") foi reproduzida e corrigida.

Os cinco executáveis foram compilados para Windows x64; PE64, importações e hashes são conferidos ao empacotar. Não houve execução nativa Windows, teste com impressora física nem comparação no Microsoft Excel. A suíte integral de todas as outras áreas do GridCraft não foi executada.

## Limites do incremento

- PageSetup cobre os membros listados. Imagens de cabeçalho, páginas pares/primeira página como objetos VBA, qualidade, comentários, erros, FirstPageNumber e todas as opções de driver ainda não estão expostos.
- PaperSize cobre Letter, Legal, A4, A3, A5, Tabloid, Executive, Ledger, B4 e B5. Margens: 0–720 pontos. PrintArea aceita uma região A1 sem qualificação de aba; títulos exigem linhas/colunas inteiras. Headers/footers são limitados a 255 unidades UTF-16 combinadas.
- A prévia usa o desenho do painel original do GridCraft, com suas limitações visuais; não é um visualizador PDF completo.
- A prévia é imutável. Configure PageSetup antes da chamada. EnableChanges=True explícito é recusado; omitir ou passar False abre a prévia fixa. Trocar o escopo/ajuste na interface abandona esse conteúdo capturado e volta à impressão normal.
- Collate=False com várias cópias é recusado. O resultado físico de cópias e opções depende do spooler/driver e continua pendente de aceitação.
- PrintToFile gera PDF do GridCraft, sem emular formatos PRN de drivers Windows. A renderização, as fontes e os objetos obedecem aos limites do renderer existente.
- ColorIndex de uma cor RGB que não esteja na paleta continua sendo recusado. Não foi implementada a política completa de aproximação de cores do Excel. Formatos numéricos com cores indexadas mantêm o mecanismo já existente e não foram ampliados nesta entrega.

## O que falta em objetos Excel

1. Workbooks.Open/Add, referências entre workbooks e Copy/Move de abas para outro/novo workbook.
2. Charts/ChartObjects e PivotCaches/PivotTables pela API VBA. Os recursos nativos de gráficos/pivôs não significam que seus objetos VBA estejam expostos.
3. Names avançados/renomeação, Hyperlinks, QueryTables, conexões, detalhes de filtros/Sort e os membros avançados do modelo Excel.
4. Restante de PageSetup/driver e aceitação em Excel/Windows/impressora.

A linguagem continua com suas lacunas próprias da v39, detalhadas em RESUME-v40.json. Esta entrega não declara paridade integral de Excel ou VBA.

## Contratos públicos consultados

- https://learn.microsoft.com/en-us/office/vba/api/excel.pagesetup
- https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.printout
- https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.colors
- https://learn.microsoft.com/en-us/office/vba/api/excel.range.columns
- https://learn.microsoft.com/en-us/office/vba/api/excel.range.rows
- https://learn.microsoft.com/en-us/office/vba/api/excel.pagesetup.zoom
- https://learn.microsoft.com/en-us/office/vba/api/excel.pagesetup.fittopageswide

Implementação e exemplos originais a partir dos contratos públicos e do código do próprio projeto.
