# GridCraft VBA v39

Continuação direta da v38, em 3 de dezembro de 2026. Trio implementado: StrConv, Print # e Line Input #.

## O que funciona

| Recurso | Entrega |
|---|---|
| StrConv | Maiúsculas, minúsculas, inicial de palavras, largura, kana e conversão ANSI/Unicode nas localidades documentadas abaixo; argumentos nomeados e constantes no editor |
| Print # | Escrita sequencial real, Output e Append, linha vazia, ponto e vírgula, zonas de 14 colunas, Tab e Spc, valores especiais e CRLF |
| Line Input # | Leitura sequencial em Input, linhas CR/CRLF, linhas vazias, fragmento final sem terminador e erro 62 no fim do arquivo |

StrConv(..., vbFromUnicode) continua sendo String (VarType 8), com os bytes ANSI preservados, inclusive comprimento ímpar. Atribuir a Byte() e reconverter com vbUnicode preserva esses bytes. LenB conta os bytes e Len conta os pares completos. CStr, atribuição String e checkpoint preservam o conteúdo bruto. Não foi criado um novo subtipo VBA para representar ANSI.

O padrão desta implementação é LCID 1033 e Windows-1252, sem consultar a configuração regional do sistema. LCIDs 0, 1033, 2057, 1046, 2070, 1031, 1036, 1034, 3082, 1040 e 1043 usam Windows-1252; 1049 usa Windows-1251; 1055 usa Windows-1254, com tratamento turco de i/I; 1041 usa Shift-JIS; 2052/4100 usam GBK; 1028/3076 usam Big5; 1042 usa EUC-KR. Outros LCIDs são recusados com erro 5.

As flags Unicode/FromUnicode, Wide/Narrow e Katakana/Hiragana contraditórias são recusadas. Wide/Narrow exigem uma das localidades asiáticas aceitas, e kana exige japonês. Caracteres não representáveis e sequências codificadas inválidas são recusados, sem substituição silenciosa. ProperCase reconhece os separadores documentados, sem tratar toda pontuação como início de palavra.

Print # e Line Input # usam o arquivo explicitamente autorizado por vba.files, sem ampliar o acesso ao sistema de arquivos. Output trunca o arquivo autorizado; Append mantém os bytes e acrescenta no final; Input lê. A saída usa Windows-1252 e CRLF. Ponto e vírgula suprime a quebra final, vírgula avança uma zona e Tab(n) usa coluna inicial 1. Números têm espaço antes e depois, conforme a regra formal consultada; Boolean, Null, Empty e Error possuem saídas próprias. Datas usam o formato curto americano e hora AM/PM deste contrato.

Line Input mantém LF isolado como conteúdo, conforme a página Office; CR ou CRLF encerram a linha. Resolve destinos String/Variant armazenados uma única vez, incluindo elementos de arrays e campos, com as proteções existentes para referências. Uma falha ao atribuir o destino não avança a posição do canal. Get/Put continuam restritos aos modos Binary/Random.

## Estado e atualização

O runtime agora usa checkpoint 19 para representar strings com bytes brutos por uma tag BSTR com base64 canônico. A importação continua aceitando checkpoints 15 a 18 com os tipos antigos; BSTR novo em versão antiga e payload inválido são rejeitados antes de alterar o estado. Atualize juntos craft-vba, GridCraft, CLI e broker fornecidos neste pacote. Todos foram recompilados para esta versão.

Use o [módulo VBA](../examples/vba/text_v39/TextDemo.bas) em um arquivo de teste.
Substitua todas as ocorrências de `GRIDCRAFT_TEXT_DEMO_PATH` no módulo pelo
mesmo caminho absoluto de um arquivo de texto descartável. O marcador é
literal. A abertura para saída apaga o conteúdo anterior. Autorize esse
caminho em `vba.files` para leitura e escrita, com `create` se o arquivo ainda
não existir. Execute `Main` e depois `Again` sem reiniciar o interpretador.
Confira se A1 e D1 contêm `café`, B1 contém `Olá Mundo` e B5 indica o fim do arquivo.
Para repetir a regressão automatizada, configure [os recursos](vba-test-resources.md)
e use `GRIDCRAFT_VBA_TEST_FILTER=live_v39` no grupo de testes do engine.
Esta árvore contém o código de demonstração. Os arquivos gerados e o gerador histórico não estão incluídos.

## Validação

Passaram **406 testes**: 280 unitários e 7 integrações do interpretador, 87 testes VBA do host, 5 do backend de arquivos e 27 da ponte. Os grupos são distintos. Os testes iniciais do novo trio falharam na v38. Os logs estão em validation/v39.

A demonstração passou pelo CLI real, escreveu bytes CP1252 conferidos, leu as linhas, verificou erros de modo e EOF, preservou os bytes de String entre chamadas, foi salva como XLSM, reaberta e executada novamente. Os 14 diagnósticos anteriores foram repetidos, fora da soma de testes: StrConv agora passa; Print/Line Input chegam à exigência de autorização, erro 70, porque o diagnóstico propositalmente não concede um arquivo. O teste integrado e a demonstração autorizada comprovam a operação de arquivos.

Rustfmt passou nos dois projetos. Clippy passou no interpretador e no engine (lib, sem dependências), com as duas supressões já documentadas para chunks_exact_to_as_chunks e needless_range_loop do Rust 1.100. Avisos de manifesto e patches não usados permanecem. O interpretador, seus testes, GUI, CLI e broker foram compilados para Windows x64; formato PE64, importações e hashes são conferidos no empacotamento.

Não houve execução nativa Windows, comparação no Excel, teste físico de impressora nem execução da suíte integral das outras áreas do GridCraft. Compilar para Windows não equivale a executar nesse sistema.

## Limites explícitos

- O suporte regional de StrConv é um subconjunto. Case usa Unicode com exceções turcas; largura cobre ASCII e kana comuns, e não todas as tabelas de Windows NLS. Hangul de meia largura, mapeamentos raros e todas as combinações de flags ainda precisam de expansão e comparação no Excel.
- Bytes BSTR ficam intactos nos caminhos citados. Outras operações genéricas de texto usam uma visão UTF-16 com substituição de sequências inválidas e podem perder essa fidelidade. A linguagem ainda não representa integralmente qualquer BSTR arbitrário em todas as suas funções.
- A entrada de StrConv tem limite de 8 MiB, com orçamento conservador de expansão de quatro vezes. Texto submetido a esse orçamento pode ser recusado antes de 8 MiB.
- Arquivos conservam o limite existente de um arquivo autorizado por workbook e 8 MiB por arquivo; cada Print # ou linha lida tem limite de 1 MiB. Não há Width #, Input #, Write # ou modos Shared/Lock completos neste incremento.
- Arquivos externos não participam do rollback da planilha: truncamentos e bytes já gravados permanecem se a macro falhar depois. O mesmo vale para escritas anteriores de uma lista Print # cuja expressão seguinte falhe.
- Datas e números impressos ainda não seguem a localidade do Windows. Os detalhes de espaços numéricos, Tab e conversões combinadas precisam de aceitação em Excel.

Continuam pendentes CallByName/GetObject, DoEvents ligado ao host, opções regionais e Hijri, chamadas nativas mais amplas, eventos COM, integração de Variant/Error, saltos gerais para blocos aninhados e layouts adicionais de LSet. Objetos Excel e impressão VBA são outra frente; veja RESUME-v39.json.

## Referências públicas consultadas

- [StrConv](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/strconv-function)
- [Print #](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/printstatement)
- [Line Input #](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/line-inputstatement)
- [Len/LenB](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/len-function)
- [MS-VBAL](https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/d5418146-0bd2-45eb-9c7a-fd9502722c74), revisão pública 3.0 de 18 de agosto de 2026

Implementação baseada nas especificações públicas e testes sintéticos originais. Nenhum código de outro produto foi usado como fonte.
