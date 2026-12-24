# GridCraft VBA v30 — eventos de edição, salvamento e fechamento

Marco histórico v30, sobre v29. A integração atual exige checkpoint 22. Na v30: Host e interpretador correspondentes: **documentEvents 2**,
checkpoint 13, UserForms 14, debugger 4. O host recusa um interpretador anterior
ao executar macros, em vez de executar sem os novos eventos.

## Ciclo de arquivo

- `Workbook_BeforeSave(ByVal SaveAsUI As Boolean, Cancel As Boolean)` executa antes
  de capturar os bytes. As alterações feitas pelo evento entram no arquivo.
- `Workbook_BeforeClose(Cancel As Boolean)` executa antes de decidir salvar ou
  mostrar a pergunta sobre alterações. Cancelar mantém o documento aberto.
- `Close SaveChanges:=True`, quando há alterações, segue BeforeClose → BeforeSave
  → captura → gravação/fechamento ao concluir a macro. Cancelar BeforeSave também
  interrompe esse fechamento, sem descartar as alterações.
- Cancelar uma operação não é uma falha da macro: alterações feitas pelo handler
  são mantidas. Um erro não tratado no handler desfaz o grupo de alterações e o
  checkpoint VBA; gravações pendentes da macro são descartadas.
- `SaveAsUI` é False em chamadas VBA Save/SaveAs. Os fluxos da interface sinalizam
  True quando houve escolha por diálogo; comandos com caminho explícito usam
  False por padrão. `file.save`/`file.saveAs` aceitam o marcador `saveAsUI`.
- `file.save`, `file.saveAs`, `file.close`, fechamento da última janela e saída
  do aplicativo usam os eventos. Pastas sem alterações também podem vetar a saída.
  Uma janela adicional do mesmo documento pode fechar sem fechar a pasta.
- O aceite de BeforeClose é mantido durante a pergunta de salvar, evitando
  executá-lo duas vezes na mesma tentativa. Cancelar a pergunta encerra esse
  aceite; uma nova tentativa executa o evento novamente. A saída mantém pastas
  já verificadas abertas até todas aceitarem sair.
- `file.close {cancel:true}` abandona a tentativa pendente; `all:true` abandona
  todas ao cancelar a saída. `checkOnly:true` verifica eventos/alterações sem
  fechar. `force:true` decide descartar alterações, mas não ignora um veto VBA.
- `file.saveBytes` continua uma consulta de codificação, sem eventos ou gravação.
  Exportações independentes e impressão/PDF não são o ciclo de Save desta entrega.

## Alterações de células

`Worksheet_Change` executa antes de `Workbook_SheetChange` para o mesmo Target.
São acrescentados os seguintes caminhos aos eventos já existentes:

| Operação | Target |
|---|---|
| Copy com Destination | Bloco de destino informado pelo comando de colagem |
| Cut com Destination / colagem de recorte | Origem e destino; uma união de áreas disjuntas na mesma planilha, ou um evento em cada planilha |
| PasteSpecial com conteúdo | Intervalo colado, incluindo repetição/transposição do comando |
| Sort | Corpo ordenado informado pelo comando, excluindo o cabeçalho |
| Insert/Delete | Intervalo inserido/excluído; linhas/colunas inteiras quando solicitado |

Os comandos equivalentes de edição, ordenação e inserção/exclusão também usam
esse contrato quando há conteúdo VBA habilitado. Consultas, Copy/Cut que apenas
preparam o clipboard, AutoFilter, dimensões, AutoFit, estilos e colagens apenas
de formato, comentários, validação ou largura não produzem Change.

Target de recorte sobreposto não conta a mesma célula duas vezes. O protocolo
admite até 1.024 áreas de evento; a união de dois retângulos usa no máximo cinco.
Target segue o intervalo retornado pelos comandos: colagens filtradas e outros
caminhos esparsos não têm uma equivalência completa com os Targets do Excel.

`Application.EnableEvents=False` suprime novas notificações. Os eventos irmãos
já gerados pela mesma operação ficam separados das alterações do handler; uma
desativação temporária, seguida de reativação, não perde o evento da outra
planilha. Permanecem os limites de 32 níveis de eventos e 1.024 eventos por bomba,
além dos limites de instruções e das operações do host.

## Verificação e limites

Os testes usam o interpretador real, arquivos temporários e projetos sintéticos
originais. Cobrem veto, ordem, bytes salvos/reabertura, falhas, recursão,
EnableEvents, sobreposição, recorte entre planilhas, Undo e saída pela interface.
O exemplo original está em `samples/events_v30` e `samples/Events-v30-Demo.xlsm`.

Não foram implementados todos os eventos Excel: Calculate, AfterSave, impressão,
mouse/teclado, novas/excluídas planilhas, objetos externos e todos os comandos de
edição continuam fora desta etapa. Eventos de Activate/Deactivate mantêm seu
subconjunto anterior. O estado EnableEvents continua com o escopo do runtime
por documento; não há uma aplicação Excel global completa.

Save/Close de macros permanecem adiados até o sucesso do grupo, conforme v29.
Undo não desfaz bytes já gravados; falhas de I/O são relatadas. Não há transação
distribuída entre disco e o histórico de Undo. Executar no Windows e validar em
arquivos Excel reais são verificações distintas dos testes sintéticos.

Referências públicas consultadas: [BeforeSave](https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.beforesave),
[BeforeClose](https://learn.microsoft.com/en-us/office/vba/api/excel.workbook.beforeclose) e
[Worksheet.Change](https://learn.microsoft.com/en-us/office/vba/api/excel.worksheet.change).
