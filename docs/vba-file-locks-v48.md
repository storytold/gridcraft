# VBA file byte-range locks — v48

Base: v47. Data: 11/12/2026. Runtime/checkpoint **22**, sem mudança no formato de variáveis persistidas.

## Implementado

- `Lock [#] numero` e `Unlock [#] numero` para o arquivo inteiro.
- Registro/byte único, `inicio To fim` e `To fim` (início implícito 1).
- Binary usa bytes inclusivos contados de 1. Random multiplica registros pelo Len do canal. Input/Output/Append ignoram o intervalo e operam sobre o arquivo inteiro.
- Expressões de limites são avaliadas uma vez e convertidas para Long, com erros de tipo/overflow capturáveis por On Error.
- Várias faixas disjuntas por canal, inclusive além do EOF atual, dentro do limite autorizado. Unlock exige o mesmo canal e os mesmos limites; sem intervalo libera todas as faixas desse canal.
- Outro canal/processo não lê ou escreve bytes bloqueados. O dono continua acessando sua faixa; bytes fora dela permanecem disponíveis. Get lê somente o prefixo acessível, evitando negar uma variável pequena por uma trava posterior no arquivo. Leitura truncada por trava é erro 70 e preserva variável/cursor.
- Escrita recusada não altera arquivo nem cursor. Close, Close sem número, reset do runtime, revogação e fechamento do documento liberam as faixas correspondentes. Travas e canais sobrevivem ao retorno normal de uma Sub e entre execuções de macros, até a liberação explícita.
- Registro cooperativo entre processos nativos, serializado por trava do SO durante a inspeção e a E/S; leases do SO determinam se cada faixa continua viva. Não há dependência de PIDs persistidos, e os slots são reutilizáveis depois de encerramento abrupto.
- Windows também chama LockFile/UnlockFile no handle autorizado para restringir acesso por outros aplicativos. As chamadas adicionais ficam na proposta [craft-win32](https://github.com/storytold/craft-libs/pull/12224). O WinSafe vem do crates.io sem modificações.
- Abertura de canais tolera uma retenção transitória de lease durante fechamento, com espera limitada; uma trava incompatível viva continua recusando acesso.

## Limites e aceitação

- Mantido o contrato existente: um arquivo regular explicitamente autorizado por workbook, até **8 MiB**; até **128 faixas ativas por caminho canônico**. Faixas sobrepostas, inclusive do mesmo canal, são recusadas com erro 70; devem ser desbloqueadas antes de estabelecer outra faixa sobreposta.
- No Unix a coordenação cooperativa usa o identificador efetivo do usuário (UID) e o diretório temporário. Processos com UIDs diferentes usam registros separados, mesmo que compartilhem o diretório pessoal. O registro deve ser privado e pertencer ao UID efetivo. Aplicativos externos, versões antigas, aliases por hardlink e sistemas com diretórios temporários diferentes não são abrangidos por esse protocolo. Isso não é uma alegação de trava mandatória Unix.
- Windows contém implementação nativa e um teste específico contra um handle externo não cooperativo. O build cruzado não prova comportamento em Windows: execução real desse teste e comparação com Excel continuam pendentes.
- Os canais/travas não são exportados no checkpoint JSON do interpretador; pertencem à sessão do host. Encerrar apenas o processo isolado do interpretador não encerra o host nem seus canais. Use Close ou reset/revogação para liberá-los.
- E/S em disco não é transacional com o undo das células. O retorno normal ou erro de uma macro não equivale a Close.
- Nenhuma mudança nos objetos Excel ou nas demais lacunas de linguagem.

## Validação

Consulte [os testes](vba-test-resources.md) com o filtro `live_v48` e o [módulo original](../examples/vba/file_locks_v48/RangeLocksDemo.bas). Defina DataPath e autorize o mesmo arquivo no host antes de executar; o exemplo altera esse arquivo e escreve resultados na planilha.

## Próximos blocos

Conversões/locale ainda pendentes em StrConv; fluxo GoTo/Resume entre blocos; DoEvents integrado à UI. Nos objetos Excel, PivotCaches/PivotTables VBA e continuação da API de gráficos permanecem pendentes.

## Referências públicas

- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/lock-unlock-statements
- https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/5ff8a0e5-4e44-45a3-92a6-3c77cea3e3c5
- https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfile
- https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-unlockfile
