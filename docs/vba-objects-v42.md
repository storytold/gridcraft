# GridCraft VBA v42 — transferências e eventos entre workbooks

4 de dezembro de 2026. Continuação da v41. As três frentes restantes agora têm implementação funcional: Copy/Move de uma aba para outro/novo workbook, Cut de blocos entre arquivos e eventos do projeto de destino. Permanecem limites de dependências e de compatibilidade, descritos abaixo.

## Entregue

| Frente | Comportamento |
|---|---|
| Worksheet.Copy/Move | Before ou After em outro workbook; omissão cria um workbook novo com apenas a aba transferida |
| Conteúdo da aba | Células, fórmulas estáticas locais, estilos, dimensões, mesclas, comentários, hyperlinks, validação/CF, objetos nativos, tabelas locais e PageSetup são transportados pelo modelo, dentro das validações de dependências |
| Estilos | Estilos reinternados no destino; cores de tema/paleta convertidas para RGB, preservando a aparência; fontes ficam explícitas |
| Identidade | Copy cria identidades novas; Move conserva a identidade da aba e de suas tabelas; referências nativas guardadas são redirecionadas e regravadas no checkpoint |
| Código da aba | O módulo de documento é copiado com a aba; conflitos de CodeName recebem nome disponível; o destino com código novo exige habilitação explícita |
| Range.Cut | Destination explícito entre workbooks; também Cut seguido de PasteSpecial xlPasteAll no outro workbook |
| Fórmulas recortadas | Referências relativas e absolutas ao bloco seguem suas novas coordenadas; formato, notas, hyperlinks, imagens de célula e mesclas seguem o pipeline nativo |
| Atomicidade | Falha ao retirar a origem ou escrever o destino desfaz a operação em ambos, inclusive se o erro for tratado pela macro |
| Eventos entre projetos | Change/SelectionChange e eventos de aba entregues ao projeto correto quando habilitado; Workbook_Activate/Deactivate por ativação VBA; BeforeSave/BeforeClose do destino com Cancel |
| EnableEvents | Estado compartilhado entre os projetos; propagação às chamadas aninhadas e restauração em falha |
| Consentimento e arquivos | Projetos abertos/copiados não herdam habilitação; handlers de outro projeto não herdam o arquivo autorizado ao chamador |
| Falha em handler | Alterações nos documentos e o estado persistido dos projetos envolvidos acompanham o rollback da macro |

ThisWorkbook permanece sendo o workbook do código que está executando, inclusive dentro do handler de outro projeto. Workbooks/ActiveWorkbook seguem a ativação lógica da aplicação; a seleção visível é confirmada no término da execução. Eventos que retornam para um projeto com uma chamada já em execução ficam em fila para seu próprio interpretador. Há limite de 16 projetos/eventos aninhados e 1.024 eventos pendentes. Isso não reproduz toda a ordem de reentrada síncrona do Excel.

SaveAs e PDF guardam a identidade do projeto que autorizou a saída, para confirmar a permissão correta no commit. Os efeitos de arquivo e impressão continuam adiados. Não há transação distribuída que reverta um arquivo já gravado se uma escrita posterior falhar.

## Validação

Passaram **431 testes selecionados**, sem falhas: 284 unitários e 7 integrações do interpretador, 108 testes VBA do host (incluindo os 9 casos v42), 5 do backend de arquivos e 27 da ponte. Não há dupla contagem dos testes focados. As suítes de UI/editor e XLSX da v41 são históricas e não entram nessa soma.

Os casos novos cobrem cópia com código/formatação/dimensões/PageSetup, habilitação separada, Move com Range guardado entre chamadas, rollback, Cut com referências absolutas, proteção da origem, clipboard, eventos de ativação, retorno de eventos ao projeto chamador, EnableEvents, Cancel, falha de handler, isolamento de autorização de arquivo e recusa de referência dinâmica antes de criar documento.

A demonstração usa o CLI real: Copy com código para novo workbook, Move de uma segunda aba, atualização de Range guardado entre chamadas, Cut, SaveAs/Save/Close/Open e salvar/reabrir/verificar os dois arquivos XLSM. Verifica também a presença do projeto VBA nos dois ZIPs.

Rustfmt e Clippy passaram. Mantidas somente as duas supressões históricas do Rust 1.100: chunks_exact_to_as_chunks e needless_range_loop. O engine também passou em cargo check para wasm32-unknown-unknown. Os cinco executáveis Windows foram recompilados; PE64, importações e hashes foram verificados. Não houve execução nativa Windows, comparação no Microsoft Excel ou teste de impressora física. A suíte integral de todas as outras áreas do GridCraft não foi executada.

## Exemplo e continuidade

Use o [módulo VBA](../examples/vba/books_v42/TransfersDemo.bas) em um arquivo de teste.
Prepare um livro descartável com as abas `CopyData`, `MoveData` e `Keep`, sem
referências externas, e salve a origem como XLSM antes de executar o exemplo:
o destino usa `ThisWorkbook.Path`. No mesmo diretório, prepare e autorize para
escrita o arquivo descartável `MultiWorkbook-v42-Result.xlsm`, mantendo-o fechado.
Não use um arquivo de produção como destino.

Execute os procedimentos na ordem `Export`, `Again`, `Import` e `Check`, no mesmo
projeto e sem reiniciar o interpretador entre as chamadas. `Export` cria o livro
de destino e move `MoveData` para ele; `Again` altera o Range guardado, salva e
fecha o destino; `Import` reabre o resultado somente para leitura; `Check` confere
o valor lido. Para repetir todo o ciclo, restaure as três abas na origem ou crie
outro livro de teste. Confira os caminhos e as autorizações antes de executar.
Para repetir a regressão automatizada, configure [os recursos](vba-test-resources.md)
e use `GRIDCRAFT_VBA_TEST_FILTER=live_v42` no grupo de testes do engine.
Esta árvore contém o código de demonstração. Os arquivos gerados e o gerador histórico não estão incluídos.

O formato do runtime continua **21**: as referências movidas são normalizadas para os objetos com UID já existentes na v41, sem criar outra tag. Os formatos 15–21 anteriores continuam aceitos pelo interpretador. Instale os executáveis da entrega juntos.

## Limites explícitos

- Transferência de uma aba por chamada. Antes/Depois no mesmo workbook mantém o comando nativo anterior; esta entrega amplia o caminho entre documentos. Não suporta seleção de array de abas.
- A aba deve ser autossuficiente: referências a outras abas, INDIRECT, dependências de tabelas em outras abas, pivôs/slicers, dados externos, Python, fonética e conteúdo opaco do pacote são recusados. Não são substituídos silenciosamente por valores.
- Move recusa remover a última aba visível e dependências vindas de outras abas/nomes globais. O projeto de origem permanece aberto.
- Conflito de nome com gráficos/CF/validações/sparklines que exijam reescrever referências de metadados é recusado. Conflitos de nomes de tabelas e nomes definidos exigem resolução prévia.
- Código do módulo de documento é transportado; módulos padrão/classes dependentes não são copiados automaticamente. Alterar a estrutura do projeto pode reiniciar seu estado persistido; o teste de Range entre chamadas usa Move de aba sem módulo de código próprio.
- Até 200 mil células armazenadas por aba, 65.536 estilos de origem, 10 mil objetos, 8 MiB de imagens flutuantes e 32 MiB de representação de transferência; até 64 redirecionamentos de Move por chamada. Sistemas de datas diferentes e formatos numéricos com cores indexadas especiais exigem tratamento futuro.
- Cut entre documentos cobre blocos autossuficientes até um milhão de células. Nomes, tabelas e regras de CF/validação sobre o bloco, mesclas parciais e fórmulas que precisem de links externos são recusados. PasteSpecial de um Cut entre documentos aceita apenas xlPasteAll, sem operação, transpose ou SkipBlanks. Arrays/spills e outros casos avançados do clipboard não têm aceitação específica nesta entrega.
- Save/Close reentrando num projeto que já está executando outro frame de projeto é recusado; não ignora seu evento cancelável. Modalidade e execução aninhada de formulários de vários projetos não foram ampliadas.
- Abertura programática não executa automaticamente código recém-aberto; sua habilitação continua separada. Eventos de foco de janelas pela interface e a ordem completa de eventos entre aplicações/projetos não foram implementados.
- Workbooks.Open/Add mantêm as opções restritas da v41. Union/Intersect e outros auxiliares com handles estrangeiros ainda não estão generalizados.

## O que falta no projeto

Objetos Excel: modelos VBA de Charts/ChartObjects e PivotCaches/PivotTables; Names/Hyperlinks/QueryTables/conexões avançados; restante de PageSetup/driver; ampliação dos limites acima e aceitação real no Excel/Windows. A linguagem mantém as lacunas da v39 registradas no RESUME. Esta entrega não declara paridade integral com Excel ou VBA.

## Contratos públicos

- https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.copy
- https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.move
- https://learn.microsoft.com/en-us/office/vba/api/excel.range.cut
- https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.activate

Implementação e exemplos originais a partir do código do projeto e das especificações públicas.
