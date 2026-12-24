# GridCraft VBA v37

Esta versão continua a v36 e conclui o próximo bloco da linguagem.

## Entrega

| Frente | Resultado |
|---|---|
| IsNumeric(Date) | Retorna False para Date, preservando a conversão numérica explícita existente |
| Randomize e Rnd | Inicialização explícita ou pelo temporizador, Rnd(0), argumento negativo reprodutível e retorno Single entre 0 inclusive e 1 exclusivo |
| Funções de datas | DateAdd, DateDiff e DatePart com os dez intervalos documentados, regras explícitas de semana e argumentos nomeados |

DateAdd ajusta o último dia do mês, incluindo anos bissextos, e mantém a hora. O número de intervalos passa pela conversão verificada a Long com arredondamento existente. DateDiff conta fronteiras de calendário e retorna Long verificado. DatePart retorna Integer. A implementação usa chrono 0.4.45, com licença MIT OR Apache-2.0, para as operações de calendário.

As funções de data aceitam valores Date/números e um conjunto explícito de textos, incluindo ISO, mês/dia/ano e dia-mês abreviado em inglês. Há verificação de datas inválidas e do intervalo de anos 100 a 9999. Os textos são limitados a 128 bytes. A fração das datas numéricas é convertida com precisão de milissegundos. Datas anteriores à época OLE usam a fração absoluta para a hora.

Foram adicionadas as constantes vbSunday a vbSaturday e vbFirstJan1/vbFirstFourDays/vbFirstFullWeek. As chamadas novas têm verificação de quantidade, nomes desconhecidos, duplicação e posições omitidas. As funções de data também podem ser usadas nas expressões puras de inspeção do depurador. Rnd e Randomize continuam fora da inspeção automática, pois alteram estado.

## Continuidade do gerador

O checkpoint continua na versão 18 e recebe o campo opcional randomState. Checkpoints antigos sem esse campo usam a semente inicial. Valores inválidos são rejeitados antes de alterar o runtime. O estado é preservado entre solicitações do host e restaurado no rollback de macros.

A sequência usa o gerador do projeto. Não se promete que os números sejam idênticos aos de Excel. O MS-VBAL exige a repetição nas condições documentadas e deixa outros detalhes da inicialização a cargo da implementação. Rnd com argumento negativo, seguido de Randomize com número, permite repetir a sequência desta implementação.

## Validação

Passaram 381 testes, sendo 262 unitários e 7 integrações do interpretador, 85 testes VBA do host e 27 testes da ponte. Os quatro testes iniciais falharam na v36 e passaram após a implementação. Os logs estão em validation/v37.

A macro Language-v37-Demo.xlsm foi executada pelo CLI real, salva, reaberta e executada novamente. Foram conferidos resultados de datas, argumentos nomeados, identidade Single, repetição da sequência e continuidade entre solicitações. O teste do host confirma que uma macro com falha restaura o estado aleatório e as células.

Também foram repetidos os 14 casos da auditoria anterior. Randomize, DateAdd, DateDiff, DatePart e IsNumeric(Date) passaram nos casos antes problemáticos. Os resultados estão em validation/v37/audit-observed.json e não entram na soma dos 381 testes.

cargo fmt passou nos dois projetos. Clippy do interpretador passou com as mesmas duas supressões documentadas desde a v33 para avisos novos do Rust 1.100. O interpretador e o executável de testes foram compilados para Windows x64. Foram conferidos PE64, importações e hashes do pacote. Os três executáveis do host são os mesmos binários verificados da v36, pois o código de produção do host não mudou neste incremento.

Não foram executados os binários Windows nem a comparação no Microsoft Excel. A compilação cruzada não substitui esses testes. A suíte integral das outras áreas do GridCraft não foi executada.

## Limites e próximos passos

O calendário implementado é gregoriano. Hijri, formatos e nomes regionais, fuso local do temporizador e consulta das regras do sistema por vbUseSystem continuam pendentes. O valor vbUseSystem é reconhecido, mas seu uso nas opções de semana devolve erro 5, em vez de assumir uma configuração regional. As opções explícitas de semana funcionam. DatePart conserva o comportamento documentado de semana 53 no fim do ano, sem substituir silenciosamente por semana ISO.

As rotinas antigas de DateSerial, CDate, Format e outros acessos a datas não foram reescritas. Esta entrega não comprova compatibilidade completa de todos os caminhos de datas, arredondamentos de subsegundos e tratamento de Null no Excel. As novas funções não receberam sugestões/assinaturas adicionais no editor visual.

Na linguagem, o próximo bloco é LSet/RSet e On expressão GoTo/GoSub. Continuam pendentes StrConv, CallByName, GetObject, entrada/saída textual, DoEvents integrado, chamadas nativas mais amplas, eventos COM e integração de Variant/Error. Consulte GridCraft-VBA-v37-auditoria.md e RESUME-v37.json para retomar.

## Referências públicas

- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/isnumeric-function
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/randomize-statement
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/rnd-function
- https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/d6cdff3d-627b-4203-9ea3-bca5def01444
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/dateadd-function
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/datediff-function
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/datepart-function
- https://learn.microsoft.com/en-us/cpp/atl-mfc-shared/date-type
