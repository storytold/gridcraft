# GridCraft VBA v41 — múltiplos workbooks

4 de dezembro de 2026. Continuação direta da v40, sem refazer as entregas anteriores. Implementa o núcleo de múltiplos workbooks e cópia de intervalos entre documentos. O modelo completo de objetos Excel continua parcial.

## Entregue

| API ou comportamento | Implementação |
|---|---|
| Workbooks | Count, Item por índice de base 1 ou nome sem diferenciar maiúsculas, chamada padrão, For Each, Parent e Application |
| Workbooks.Add | Workbook vazio; Template omitido ou xlWBATWorksheet |
| Workbooks.Open | XLSX/XLSM explicitamente autorizado; Filename, ReadOnly, Password e WriteResPassword (campo `modifyPassword` do host). Se o arquivo exigir senha para alteração, forneça a senha correta ou abra com ReadOnly:=True. A permissão de escrita no arquivo também é necessária para editar o original. UpdateLinks omitido ou 0; demais opções têm validação restrita |
| ThisWorkbook | Documento que contém o código em execução; não muda com Add/Open/Activate |
| ActiveWorkbook / Workbook.Activate | Ativação lógica durante a macro; seleção real aplicada ao terminar com sucesso |
| Range/Cells/Worksheets globais | Seguem o workbook ativo; objetos já obtidos continuam vinculados ao seu documento |
| Referências | Workbook, Worksheet e demais objetos nativos transportam identidade do documento; caches e mapas de abas separados |
| Save/SaveAs/Close | Caminhos, permissões e efeitos pendentes por documento; nome pendente disponível à coleção após SaveAs |
| Workbook.ReadOnly | Consulta e bloqueio de sobrescrita por VBA ou pelo comando nativo de salvamento; edições na memória continuam permitidas |
| Range.Copy Destination | Cópia explícita entre workbooks pelo pipeline nativo, com fórmulas relativas e estilos |
| Persistência do runtime | Referências entre chamadas, abas renomeadas e arquivos fechados/reabertos com identidade diferente |
| Falha / cancelamento | Rollback das alterações nos documentos envolvidos; documentos criados/abertos pela macro com falha são removidos |
| Undo | Um grupo por documento alterado; desfazer é uma ação separada em cada documento |
| Editor | Workbooks, ActiveWorkbook, ReadOnly, Activate e assinaturas Open/Add/Item; encadeamento sem executar propriedades |

## Uso básico

```vb
Dim destino As Object
Set destino = Workbooks.Add(xlWBATWorksheet)
ThisWorkbook.Worksheets(1).Range("A1:B4").Copy _
    Destination:=destino.Worksheets(1).Range("C3")
ThisWorkbook.Activate
```

Open requer autorização explícita do arquivo no host, concedida por vba.files ou pela interface existente de autorização de arquivos. SaveAs segue o mesmo mecanismo para a saída. Uma autorização permite um arquivo de até 8 MiB por projeto, com canais de arquivo bruto fechados; ela não é gravada no XLSM. Abrir um documento já aberto reutiliza sua identidade. SaveAs mantém o handle exato do arquivo recém-produzido, de modo que Open posterior leia a nova versão sem reabrir um caminho fornecido pela macro. Arquivos abertos pela macro não herdam consentimento para executar código.

Uma macro continua executando no projeto de origem mesmo após ativar outro documento. Ao terminar, a seleção visível acompanha ActiveWorkbook; executar outra macro a partir daí usa o projeto selecionado. ThisWorkbook.Activate devolve o foco ao projeto de origem.

## Eventos e transações

Os handlers do projeto de origem continuam funcionando para alterações nesse documento, incluindo Copy de outro workbook para ele. Alterações em documentos estrangeiros não executam os handlers do projeto de origem nem habilitam automaticamente os projetos estrangeiros. Eventos entre projetos e eventos de ativação de workbooks ainda não foram implementados.

Save/SaveAs/Close e impressão são liberados somente após execução bem-sucedida, como nas entregas anteriores. Uma falha VBA antes da conclusão não salva as saídas pendentes. Depois que começou a escrita dos arquivos, não há transação distribuída que reverta arquivos já gravados se uma escrita posterior falhar. Undo não desfaz efeitos externos já concluídos. Close oculta o documento da coleção imediatamente e invalida seus handles; o fechamento real ocorre ao confirmar a execução. Reabrir o mesmo arquivo exige uma próxima chamada de macro, após esse Close ter sido confirmado.

## Checkpoint e exemplo

Runtime checkpoint **21**. Adiciona contextos de workbook e referências com UID. Importa os formatos 15–20 anteriores; tags de múltiplos workbooks não são aceitas nos formatos antigos. Checkpoints malformados são recusados sem restauração parcial. Atualize interpretador, GUI, CLI e broker juntos.

Use o [módulo VBA](../examples/vba/books_v41/BooksDemo.bas) em um arquivo de teste.
Confira os caminhos e autorize apenas arquivos descartáveis antes da execução.
Para repetir a regressão automatizada, configure [os recursos](vba-test-resources.md)
e use `GRIDCRAFT_VBA_TEST_FILTER=live_v41` no grupo de testes do engine.
Esta árvore contém o código de demonstração. Os arquivos gerados e o gerador histórico não estão incluídos.

## Validação

Passaram **436 testes selecionados**, em grupos distintos: 283 unitários e 7 integrações do interpretador, 99 testes VBA do host (incluindo os 7 novos de múltiplos workbooks), 5 do backend de arquivos, 27 da ponte e 15 do editor. O núcleo VBA/ponte/arquivos soma 421. A demonstração com dois arquivos é uma verificação adicional, fora dessa soma.

Também passou a demonstração pelo CLI real com dois workbooks e verificação dos arquivos gravados, incluindo reabertura após a substituição atômica do arquivo. Rustfmt e Clippy passaram para o interpretador e o engine; as duas supressões históricas do Rust 1.100 (chunks_exact_to_as_chunks e needless_range_loop) foram mantidas. A ponte foi testada com uma thread, conforme a limitação de arquivo temporário já registrada na v40. Logs em validation/v41.

Os cinco executáveis do pacote foram compilados para Windows x64 e conferidos como PE64, com hashes e dependências. Não houve execução nativa no Windows, comparação no Microsoft Excel nem teste em impressora física. A suíte completa de todas as áreas do GridCraft não foi executada. Os testes de impressão/XLSX da v40 permanecem históricos e não entram na contagem desta versão.

## Limites e próximo trabalho

- Add aceita o workbook vazio com planilha; templates de arquivo, outros tipos de folha e SheetsInNewWorkbook configurável ainda não são expostos.
- Open não oferece XLS legado, texto/CSV, recuperação de arquivo corrompido, atualização de links, notificações, MRU ou opções de localidade. Parâmetros com semântica não suportada são recusados. Macros do arquivo aberto não são executadas automaticamente.
- Até 64 documentos/contextos por sessão/chamada; cópia explícita entre workbooks até um milhão de células. O tratamento de fórmulas e objetos segue o pipeline nativo existente; não equivale a todos os casos de links externos do Excel.
- Cut, Copy/Move de abas entre workbooks ou para um workbook novo, operações envolvendo misturas de ranges de vários documentos e todos os auxiliares que recebem ranges estrangeiros ainda estão pendentes. Union/Intersect com handles estrangeiros ainda não são expostos.
- A coleção é um snapshot no início do For Each. Não há restauração de documentos abertos/handles entre sessões do aplicativo; a persistência de handles é entre chamadas no mesmo runtime.
- Eventos entre projetos, ativação/desativação de workbook e execução de projetos estrangeiros com consentimento separado ainda pendem.
- Charts/ChartObjects, PivotCaches/PivotTables pela API VBA, Names avançados, Hyperlinks/QueryTables/conexões e restante de PageSetup continuam pendentes.

A linguagem mantém suas lacunas da v39; esta entrega é da camada de objetos/host. Consulte RESUME-v41.json para os itens separados.

## Referências públicas

- https://learn.microsoft.com/en-us/office/vba/api/excel.workbooks
- https://learn.microsoft.com/en-us/office/vba/api/excel.workbooks.add
- https://learn.microsoft.com/en-us/office/vba/api/excel.workbooks.open
- https://learn.microsoft.com/en-us/office/vba/api/excel.application.thisworkbook
- https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.copy

Implementação e exemplos originais a partir do código do projeto e dos contratos públicos. Diferenças de escopo estão descritas acima, sem declarar paridade integral.
