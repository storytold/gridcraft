# GridCraft VBA v38

A v38 continua a v37 e implementa o trio solicitado, LSet, RSet e On expressão GoTo/GoSub.

## Comportamento

LSet e RSet preservam a largura atual do destino String, inclusive quando guardado em Variant. LSet completa com espaços à direita; RSet completa à esquerda. Se a origem for maior, ambos mantêm seus caracteres iniciais até a largura do destino. A largura é medida em unidades UTF-16, como nas outras rotinas de strings do projeto. Se o corte separar um par substituto, a operação é recusada sem escrever o resultado.

Os destinos incluem variáveis locais e de módulo, parâmetros ByRef, strings fixas, elementos de arrays, campos de UDT, campos armazenados de classes e membros de With. Índices são resolvidos uma única vez, e leases impedem redimensionamento do array durante a avaliação da origem. Propriedades não substituem variáveis armazenadas nessa instrução. A largura de strings é capturada antes da avaliação da origem.

O destino Variant precisa conter String ou, no caso de LSet, um UDT. Variant numérico ou Empty não é convertido implicitamente em destino String. A origem de uma atribuição de string usa as coerções normais. Null e valores incompatíveis mantêm seus erros. RSet recusa UDTs.

On expressão GoTo/GoSub avalia o seletor uma única vez, converte a Integer e seleciona um rótulo por posição, a partir de 1. Zero ou uma posição acima da lista continua na instrução seguinte. Seletores negativos ou superiores a 255 levantam erro 5 após a conversão. Overflow na conversão a Integer mantém erro 6. Há suporte a listas que misturam nomes e números de linha.

Todos os destinos das listas são conferidos ao analisar a procedure, incluindo os que não seriam escolhidos na execução. Rótulos inexistentes ou ambíguos são recusados. On…GoSub reutiliza a continuação e os limites do GoSub existente, com Return, chamadas aninhadas, tratamento de erros e restauração de With. As instruções novas participam dos pontos de parada do depurador. LSet/RSet também são aceitos como atribuições explícitas no Immediate.

## LSet entre UDTs

A especificação MS-VBAL, seção 5.4.3.6, deixa a representação e a cópia de memória de UDTs a cargo da implementação. Esta versão define uma imagem própria, compacta e little endian, distinta do formato de disco de Get/Put e do ABI nativo do Windows.

A imagem aceita Byte, Integer, Long, LongLong/LongPtr, Single, Double, Date, Currency, Boolean, strings fixas UTF-16, arrays fixos e UDTs aninhados desses tipos. Campos seguem a ordem da declaração, sem padding. Arrays seguem a ordem interna do projeto. Boolean ocupa dois bytes, Currency oito bytes com escala de quatro casas e cada unidade de string fixa ocupa dois bytes.

A cópia usa o menor tamanho entre origem e destino. Bytes restantes do destino são mantidos. A imagem tem limite de 1 MiB e profundidade de 32 níveis, além dos limites de alocação do runtime. Todas as conversões, verificações de limites e locks acontecem antes das escritas nos campos vivos. Referências ByRef a campos escalares continuam apontando para os mesmos slots.

UDTs com String de tamanho variável, Variant, objetos ou arrays dinâmicos não possuem imagem de cópia suportada nesta versão. A operação devolve erro 5. Imagens que produzam valores não finitos ou UTF-16 inválido são recusadas. Arrays com leases ativos mantêm as restrições de escrita do runtime.

Este formato não promete os mesmos offsets ou bytes do UDT no Excel Windows. Macros que dependem do layout nativo de memória precisam de adaptação e validação específica.

## Validação

Passaram 393 testes, sendo 273 unitários e 7 integrações do interpretador, 86 testes VBA do host e 27 da ponte. Os três testes iniciais falharam na v37. Os logs estão em validation/v38.

Os novos testes cobrem alinhamento e truncamento, Variant, strings fixas, UTF-16, arrays e índices executados uma vez, ByRef, With, campos públicos de classes, imagens de UDT e falhas sem alteração parcial dos campos. Também cobrem seleção de destinos, limites e conversões do seletor, rótulos inválidos, chamadas GoSub aninhadas e retomada após erro.

A macro Trio-v38-Demo.xlsm passou pelo CLI real, foi salva, reaberta e executada novamente. O teste do host confirma continuidade entre solicitações e restauração do runtime e das células quando uma macro falha. Os 14 casos da auditoria anterior foram repetidos; LSet, RSet e On…GoTo agora passam nos casos antes problemáticos. Esses casos diagnósticos não entram na soma dos testes aprovados.

cargo fmt passou nos dois projetos. Clippy do interpretador passou com as mesmas duas supressões documentadas desde a v33 para avisos introduzidos pelo Rust 1.100. O interpretador e o executável de testes foram compilados para Windows x64. PE64, importações e hashes foram conferidos no empacotamento. Os três executáveis de produção do host são os binários verificados da v36, preservados também na v37, pois seu código de produção não mudou.

Não houve execução nativa no Windows nem comparação no Microsoft Excel. A suíte integral das outras áreas do GridCraft não foi executada. O checkpoint permanece 18; as instruções novas não alteram os tipos serializados.

## Limites e continuidade

Os destinos de GoSub continuam sujeitos ao escopo de procedure do mecanismo existente. Saltos gerais para dentro de blocos aninhados ainda não têm cobertura completa. A verificação dos nomes dos rótulos não elimina essa limitação do fluxo. A rejeição de cortes em pares substitutos continua sendo um limite da representação de strings do projeto. As novas instruções não receberam sugestões adicionais no editor visual.

O próximo bloco da linguagem é StrConv e entrada/saída textual. Continuam pendentes CallByName/GetObject, DoEvents integrado, configurações regionais, vbUseSystem/Hijri, chamadas nativas mais amplas, eventos COM e integração de Variant/Error. Veja GridCraft-VBA-v38-auditoria.md e RESUME-v38.json.

## Referências públicas

- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/lset-statement
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/rset-statement
- https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/ongosub-ongoto-statements
- https://learn.microsoft.com/en-us/openspecs/microsoft_general_purpose_programming_languages/ms-vbal/d5418146-0bd2-45eb-9c7a-fd9502722c74

Foram consultadas as seções 5.4.3.6, 5.4.3.7, 5.4.2.13 e 5.4.2.16 da especificação pública MS-VBAL, revisão 3.0 de 18 de agosto de 2026. Nenhuma implementação de outro produto foi usada como fonte.
