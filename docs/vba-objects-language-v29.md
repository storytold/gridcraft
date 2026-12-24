# GridCraft VBA v29 — contrato implementado

2026-12-02. Incremento sobre v28; o modelo Excel e a linguagem continuam parciais.
Use host e interpretador desta entrega juntos: checkpoint **13**, debugger 4,
UserForms 14. Checkpoints antigos não são convertidos silenciosamente.

## Objetos Excel

| Área | Disponível nesta versão | Limites |
|---|---|---|
| Busca | Find, FindNext, FindPrevious; After, LookIn, LookAt, ordem, direção e MatchCase; Nothing quando ausente | Até 1 milhão de células e 16 MiB de texto examinado; MatchByte/SearchFormat não implementados; estado de busca pertence ao interpretador |
| Regiões | CurrentRegion; SpecialCells para constantes, fórmulas, vazias, comentários, visíveis, última célula, todas as validações e todas as formatações condicionais | Até 1 milhão de células e 65.536 áreas; SameValidation/SameFormatConditions não implementados; CurrentRegion recusa planilha protegida |
| Várias áreas | Count, Address, Areas/Item, Cells, For Each e Clear/ClearContents/ClearFormats/Merge/UnMerge | Outros membros usam a primeira área; não é um modelo completo de Union/Intersect |
| Ordenação | Sort com até 3 chaves, cabeçalho, direção, MatchCase e orientação | Sem listas personalizadas, opções textuais, ordenação de PivotTables ou métodos linguísticos alternativos |
| Filtro | AutoFilter; Field relativo ao intervalo, critérios simples, AND/OR, lista de valores e Top/Bottom | Sem SubField, agrupamento de datas, cores/ícones ou controle individual de VisibleDropDown; Field omitido alterna filtro |
| Cópia | Copy/Cut com Destination ou clipboard interno; PasteSpecial com modos existentes do host, operação aritmética, SkipBlanks e Transpose | Não integra clipboard do sistema; destinos delimitam o bloco inicial; colagem especial repete blocos compatíveis na área de destino |
| Estrutura | Insert/Delete com deslocamento e linhas/colunas inteiras | CopyOrigin alternativo não implementado |
| Dimensões | RowHeight/ColumnWidth; Height/Width; Rows.AutoFit e Columns.AutoFit | Alturas em pontos; largura de coluna usa conversão do host, não medição idêntica ao Excel |
| Workbook | Save, SaveAs, Close, Saved, FullName, Path | Uma pasta de trabalho alvo; salvamento .xlsm/52 ou .xlsx/51 sem perda de VBA; sem senhas e demais opções avançadas |
| Worksheet | Copy/Move com Before/After no mesmo workbook; Visible/very hidden; Protect/Unprotect e leituras de proteção/filtro | Criar novo workbook por Copy/Move sem destino não implementado; proteção segue permissões do host; sem UserInterfaceOnly, hyperlinks e PivotTables |
| WorksheetFunction | VLookup, HLookup, Match, Index, CountIf, SumIf, IfError, If, Round, RoundUp e RoundDown, além dos agregadores anteriores | Usa o motor de fórmulas existente; não assegura a matriz completa de coerções, erros e variantes de referência do Excel |
| Editor | Conclusão dos membros novos e assinaturas com parâmetros nomeados | Ajuda estática; não executa getters para inferir tipos |

Mutações passam pelos comandos do host, com proteção, recálculo e agrupamento de
Undo/rollback. As APIs novas não completam a cobertura de eventos Change de todos
os caminhos de edição. BeforeSave e a ordenação/cancelamento de BeforeClose não
são implementados por este incremento.

Save/SaveAs capturam o conteúdo no momento da chamada, mas só gravam após sucesso
da macro. Close também é adiado. Uma falha na macro descarta esses efeitos. Uma
transação aceita um único nome de arquivo; Save repetido atualiza a captura.
SaveAs exige um arquivo explicitamente autorizado para escrita por `vba.files`
ou o próprio caminho do documento. Não abre um diálogo nem concede acesso pelo
texto passado pela macro. Não há transação distribuída entre disco e Undo: uma
falha de I/O na conclusão é relatada e Undo não desfaz gravações já realizadas.

## Sufixos, constantes e DefType

- Declarações com `%`, `&`, `^`, `!`, `#`, `@`, `$` fixam respectivamente Integer,
  Long, LongLong, Single, Double, Currency e String.
- Uso como `v!` resolve o nome e confere o tipo declarado. Não chama CSng e não
  converte um Variant em Single. Incompatibilidade é erro de compilação, inclusive
  em trecho que não seria executado.
- O vínculo inclui variáveis, parâmetros, retornos e declarações públicas de
  módulos. Sufixos em membros sem tipo resolvível estaticamente são recusados;
  não há verificação semântica completa de bibliotecas de tipos externas.
- Constantes tipadas recebem coerção verificada ao avaliar a constante. Literais
  Integer/Long, limites negativos e padrões hexadecimais/octais usam os caminhos
  existentes e a complementação desta versão. Single/Currency/LongLong anteriores
  são preservados.
- DefType afeta declarações e variáveis implícitas; deve preceder declarações e
  não pode repetir intervalos de letras. Campos de UDT não herdam DefType.
- As regras estáticas cobrem o subconjunto implementado. Byte e a matriz completa
  de promoção/coerção de Variant continuam pendências da linguagem.

## Pendências fora deste incremento

Aceitação de macros reais e arquivos Excel independentes; execução nativa Windows;
ADO/COM com provedores reais, marshalling completo e APIs externas; importação e
designer completos de UserForms; impressão via VBA; eventos de todos os caminhos;
interfaces e tempo de vida completos; IntelliSense semântico completo. Recursos
anteriores nessas áreas permanecem os subconjuntos descritos nos documentos próprios.

Os testes desta entrega usam projetos e dados sintéticos originais. Eles não
demonstram compatibilidade total com Excel nem com uma aplicação de produção.
