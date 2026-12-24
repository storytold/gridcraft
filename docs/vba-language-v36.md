# GridCraft VBA v36

Implementados os três incrementos solicitados da linguagem, sobre a v35 existente.

## Comportamento implementado

- Aritmética com operandos declarados Variant promove resultados que excedem Byte, Integer, Long ou Single. O subtipo resultante é preservado no runtime. Operações com tipos fixos e atribuições a destinos menores continuam verificando overflow. Currency, Decimal, Double e LongLong mantêm seus limites.
- Comparações distinguem tipos declarados dos subtipos guardados em Variant. Dois Variant numérico/String seguem a ordenação de categorias da documentação do Office. Número declarado exige conversão numérica do texto em Variant. String declarada usa comparação textual com Variant. Comparações Single/Double usam a precisão de Single, conforme a referência da Microsoft.
- And, Or, Xor, Eqv e Imp tratam Null e validam o outro operando. Os 45 pares de True, False e Null foram cobertos. A avaliação continua executando ambos os operandos. False And Null resulta False, True Or Null resulta True e False Or Null resulta Null.

Os tipos são consultados sem executar getters ou índices adicionais. A resolução cobre variáveis, parâmetros, retornos de funções, propriedades de classes do projeto, membros padrão declarados, arrays e campos de UDT. As mesmas regras são usadas na execução, Select Case, incremento de For, constantes e operações puras do depurador, respeitando o frame selecionado.

Alguns contratos de membros do host são conhecidos estaticamente. Chamadas tardias de objetos sem contrato conhecido continuam tratadas como Variant. Não foi implementada uma biblioteca completa de tipos COM.

## Validação

Passaram 371 testes, sendo 253 unitários e 7 de integração do interpretador, 84 testes VBA do host e 27 da ponte. As três regressões iniciais falharam na implementação anterior. Os logs estão em validation/v36.

A demonstração Variants-v36-Demo.xlsm foi executada, salva, reaberta e executada novamente pelo CLI real. O teste do host também verifica estado entre solicitações e restauração de células e runtime após overflow em operação de tipo fixo. Getters e índices são contados para evitar avaliação duplicada.

cargo fmt passou nos dois projetos. Clippy do interpretador passou com as duas supressões já usadas nas versões anteriores para avisos introduzidos pelo Rust 1.100. Os executáveis Windows x64 e o executável de testes foram compilados para Windows e tiveram PE64, dependências e hashes conferidos.

A execução nativa no Windows e a aceitação no Microsoft Excel permanecem pendentes. A compilação cruzada não substitui esses testes. Não foi rodada a suíte integral de todas as áreas do GridCraft.

O formato de checkpoint permanece 18. Os novos metadados de expressão e With são usados durante a execução e não exigem alteração da serialização.

## Auditoria Microsoft

Consulte GridCraft-VBA-v36-auditoria.md para as lacunas reproduzidas, limites encontrados no código e decisões em trechos divergentes da documentação. Foram executados 14 casos de auditoria adicionais, que são diagnósticos de funcionalidades pendentes e não integram a contagem de testes aprovados.

Não há porcentagem de compatibilidade calculada. A revisão não é uma prova de conformidade com toda a especificação VBA.

Continue a partir de RESUME-v36.json e deste conjunto de fontes e executáveis. Byte, Borders e Variant/Error das versões anteriores estão incluídos.
