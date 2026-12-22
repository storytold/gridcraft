# GridCraft VBA v58 | Pendências verificadas

**22 de dezembro de 2026 · Código do ZIP anexado · Linux x86-64 · Rust 1.100.1**

## Onde começar

Priorize cálculos que entregam um número incorreto sem avisar e decisões que a macro toma sem ouvir o usuário. Em seguida, amplie as funções de planilha e a integração com o recálculo. O editor atual já suporta depuração e sugestões. Ele pode acompanhar cada mudança com ajustes pontuais.

## 1. Falhas reproduzidas que podem passar despercebidas

Em uma pasta de trabalho nova, usei A1 = 10, A2 = 20, A3 com a fórmula `=1/0`, B1 = 100 e B2 = 200. Os resultados abaixo vieram de execução do GridCraft. Os nomes de funções na primeira tabela se referem a `WorksheetFunction`, salvo quando indicado.

| Cenário | Resultado da v58 | Critério para a correção |
|---|---|---|
| `Sum(Range("A1:A3"))` | 30, sem erro. Na célula, `=SUM(A1:A3)` dá `#DIV/0!` | Propagar o erro ao VBA. Impedir que o total parcial pareça válido. |
| Mesmo intervalo com `Average`, `Min` e `Max` | 15, 10 e 20, sem erro | Testar erros nessas funções separadamente de `Count` e `CountA`. |
| `Sum(True, 2)` | 1 | Tratar o booleano direto segundo a regra da função da planilha. Incluir testes separados para booleanos dentro de intervalos. |
| `CountA("abc")` e `CountA(Array("a","b",3))` | Erro 13 e resultado 1, respectivamente | Contar texto e números. Cobrir também vazio, texto vazio e erros. |
| `arr = Range("A1:B2").Value` | `arr(2,2)` vale 200. `Index(arr,2,2)` e `VLookup(20,arr,2,False)` dão erro 1004. Ambos devolvem 200 com o intervalo direto. | Manter as duas dimensões ao converter a matriz em argumento para o cálculo. |
| `Range("A1").Formula` | Texto vazio embora a célula contenha 10 | Retornar a constante quando a célula tiver valor e distinguir células vazias. |
| `FormulaLocal` em pt-BR | Atribuir `=SOMA(A1:A2)` é aceito e a célula mostra `#NAME?`. Com `Formula` e `=SUM(A1:A2)` o resultado é 30. | Traduzir nomes e separadores nas duas direções. Cobrir também números e literais de texto. |
| Segunda-feira, 21/12/2026 | `Weekday` devolve 2 tanto com `vbMonday` quanto com `vbSunday`. `DatePart("w",...)` dá 1 e 2. | Usar a regra já disponível no módulo de datas e testar os sete primeiros dias possíveis. |

### Por onde investigar no código

- Em `craft-vba/src/excel.rs`, a função `numbers` coleta números de intervalos e trata outros valores como texto ou vazio. Os caminhos de argumentos diretos e matrizes têm regras diferentes. Corrigir por função para preservar a semântica de contagem.
- Em `craft-vba/src/excel/operations.rs`, `worksheet_function` percorre os elementos e usa um único separador de linha para a matriz inteira. A estrutura de linhas e colunas se perde.
- Em `gridcraft/crates/engine/src/cmd/vba.rs`, a leitura de `formulas` devolve nulo quando falta uma fórmula. Em `craft-vba/src/excel.rs`, `Formula` e `FormulaLocal` compartilham o mesmo caminho.
- Em `craft-vba/src/vba/builtins.rs`, `Weekday` consulta apenas o primeiro argumento. Já existe `weekday_number` em `craft-vba/src/vba/dates.rs`.

## 2. Interação e estado do aplicativo

| Recurso | Resultado medido | Próximo teste de aceitação |
|---|---|---|
| `MsgBox("Continuar?", vbYesNo)` | Retorna 1, equivalente a OK. O host enfileira a mensagem e responde imediatamente. | Sim deve retornar 6 e Não deve retornar 7. Com Cancelar disponível, verificar também 2. Sem interface, impedir confirmações automáticas. |
| Entrada e escolha de arquivos | `InputBox` dá erro 5. `Application.InputBox`, `GetOpenFilename` e `GetSaveAsFilename` dão 438. | Distinguir resposta vazia, cancelamento e entrada válida. Manter as permissões de arquivos. |
| `ScreenUpdating`, `DisplayAlerts`, `Interactive` | Após atribuir False, os três continuam True. | Verificar a leitura e o efeito durante a execução, inclusive com falha e cancelamento. |
| `Calculation` | O modo manual −4135 volta como automático −4105. `Calculate` falha com 438 em Application, Worksheet e Range. | Alterar um precedente em modo manual, conferir o valor antes e depois de calcular e testar a volta ao automático. |
| `StatusBar` e `CutCopyMode` | A barra devolve False após atribuir texto. Ler `CutCopyMode` dá 438. | Validar texto exibido, restauração da barra e cancelamento de cópia. |
| `EnableEvents` | A leitura após desativar retorna False, como esperado. | Preservar os testes de eventos existentes. |

A resposta fixa de `MsgBox` está em `gridcraft/crates/engine/src/cmd/vba.rs`, na operação `host/message`. O interpretador envia texto e título em `craft-vba/src/vba/interp.rs`. O parâmetro de botões precisa atravessar essa comunicação.

## 3. O que falta na linguagem VBA

Os casos desta seção foram executados no interpretador com configuração pt-BR.

| Grupo | Lacunas reproduzidas |
|---|---|
| Datas e horas | `#12/22/2026#` e `#8:30:00 AM#` falham na compilação. `MonthName` e `WeekdayName` aparecem como funções indefinidas. `DatePart` rejeita `vbUseSystem` nas regras semanais. |
| Escolha, listas e mensagens de erro | `Switch`, `Filter`, `Partition` e `Error(5)` não foram reconhecidas. `Choose`, `IIf` e `Like` passaram nos exemplos simples. |
| Operações em bytes | `AscB`, `ChrB`, `LeftB`, `RightB`, `MidB` e `InStrB` não foram reconhecidas. `LenB("Olá")` devolveu 6. |
| Funções financeiras chamadas diretamente no VBA | As 13 chamadas a `Pmt`, `IPmt`, `PPmt`, `PV`, `FV`, `Rate`, `NPer`, `NPV`, `IRR`, `MIRR`, `SLN`, `SYD` e `DDB` foram reportadas como indefinidas. O teste não avaliou as equivalentes em células. |
| Regionalização | A comparação textual de “Á” com “B” devolveu 1. Falta ordenação linguística regional. `FormatCurrency(1234.56)` deu R$ 1.234,56 e `CDbl("1.234,56")` devolveu 1234,56. |

## 4. Objetos do Excel e editor

### Ausências verificadas em execução

As chamadas abaixo produziram erro 438, salvo indicação diferente.

- **Funções de planilha.** `SumIfs`, `CountIfs`, `SumProduct`, `Text` e `XLookup`. A fórmula `=SUMIFS(B1:B2,A1:A2,20)` já devolve 200 na célula. O trabalho para esse caso está no acesso pelo VBA. `Application.Sum` e `Application.Evaluate` também falharam.
- **Funções VBA em células.** A função pública do exemplo `=AuditDouble(3)` resultou em `#NAME?`. Faltam registro, dependências, recálculo e tratamento de alterações feitas pelas funções. `Application.Volatile` e `Application.Caller` falharam.
- **Intervalos.** `Formula2`, `FormulaR1C1`, `HasFormula`, `HasArray`, `DisplayFormat`, `AutoFill`, `Left`, `Top`, `Locked`, `Style`, `FormulaHidden` e `EntireRow.Hidden`. Os exemplos de `Address`, `Offset`, `Text` e `ColumnWidth` funcionaram.
- **Pastas e planilhas.** `ThisWorkbook.Connections`, `ActiveSheet.QueryTables`, `ActiveSheet.CodeName` e `ThisWorkbook.VBProject`. O uso interno de nomes de código para eventos já existe.

### Cobertura parcial verificada no código e nos registros do pacote

| Área | Próxima ampliação |
|---|---|
| Editor | A lista de sugestões de `WorksheetFunction` em `gridcraft/crates/ui-egui/src/vba_ui/editor/intelligence.rs` tem 11 nomes. O interpretador trata 17. Alinhar `Sum`, `Max`, `Min`, `Average`, `Count` e `CountA`. Manter a sincronização de uma pasta Git com arquivos de módulos como melhoria independente. |
| Formas | Já há formas geométricas e caixas de texto. Faltam nomes editáveis e persistentes, imagens, grupos, controle de sobreposição, integração com gráficos e controles, `OnAction` e formatação de trechos de texto. |
| Formatação condicional | Regras clássicas e seis famílias avançadas já existem. Ampliar conjuntos de ícones, critérios estritos, cores de tema, bordas internas e múltiplas áreas. |
| Gráficos e tabelas dinâmicas | Ampliar eixos, rótulos, pontos, tendências e barras de erro. Para pivôs, acrescentar gráficos dinâmicos, segmentações e linhas do tempo. |
| Eventos e automação | Ampliar `WithEvents` para fontes do aplicativo e COM. Testar matrizes SAFEARRAY e parâmetros ByRef no transporte COM. O ByRef da linguagem já existe. |
| Formulários e dados | Testar controles, eventos e vínculos de formulários complexos, arquivos FRM/FRX, conexões, consultas e atualização externa. O ADO atual tem um subconjunto próprio sobre SQLite. |
| Arquivos e Windows | Abrir, executar, salvar e reabrir cópias representativas de XLSM no GridCraft e no Excel. Conferir módulos, formulários, desenhos, fórmulas, eventos e dados. Executar a automação COM em Windows real. |

## 5. Ordem sugerida para desenvolvimento

1. **Corrigir resultados silenciosos.** Transformar os casos da primeira tabela em testes de regressão. Dar prioridade aos totais, a `Range.Formula`, ao tratamento de matrizes e a `Weekday`.
2. **Consertar a interação.** Fazer `MsgBox` aguardar uma escolha válida e dar suporte a `InputBox`. Testar execução sem interface e cancelamento.
3. **Implementar cálculo e estado de Application.** Começar pelo modo de cálculo e pelas três formas de `Calculate`. Testar erros, efeitos visíveis e restauração do estado.
4. **Ampliar funções e intervalos.** Começar por `SumIfs`, `CountIfs`, `SumProduct`, fórmulas locais e operações de intervalo. Atualizar as sugestões do editor na mesma entrega.
5. **Integrar funções VBA às células.** Cobrir dependências, recálculo, erros e permissões antes de ampliar os objetos gráficos e a automação externa.

## Como a análise foi feita

- Conferi os 2.697 arquivos listados no manifesto. Todos corresponderam. O ZIP e os fontes extraídos foram preservados.
- Recompilei o interpretador, o motor utilizado nos testes e o simulador de COM. Passaram 321 testes unitários, 14 de processo e 145 de integração VBA. Repeti os seis casos novos da v58 em pt-BR, já incluídos nos 145.
- Reexecutei as 11 verificações de `vba_audit_v58`. Os resultados coincidiram com os do pacote. Executei mais 93 verificações do motor em duas macros por localidade, em en-US e pt-BR, além de casos isolados do interpretador. Essas verificações incluem casos de controle e falhas e não entram na contagem de testes aprovados.
- Não executei o Excel, a interface gráfica completa, servidores COM reais ou todas as suítes do GridCraft. Os resultados não permitem estimar um percentual global de compatibilidade.

### Referências de comportamento

[MsgBox](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/msgbox-function) · [InputBox](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/inputbox-function) · [Weekday](https://learn.microsoft.com/en-us/office/vba/language/reference/user-interface-help/weekday-function) · [Sum](https://learn.microsoft.com/en-us/office/vba/api/excel.worksheetfunction.sum) · [CountA](https://learn.microsoft.com/en-us/office/vba/api/excel.worksheetfunction.counta) · [Index](https://learn.microsoft.com/en-us/office/vba/api/excel.worksheetfunction.index) · [Formula](https://learn.microsoft.com/en-us/office/vba/api/excel.range.formula) · [FormulaLocal](https://learn.microsoft.com/en-us/office/vba/api/excel.range.formulalocal) · [Calculation](https://learn.microsoft.com/en-us/office/vba/api/excel.application.calculation)
