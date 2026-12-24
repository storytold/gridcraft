Option Explicit
Private banco As ADODB.Connection

Public Sub InicializarBanco()
    Set banco = New ADODB.Connection
    banco.Open "Provider=GridCraft.SQLite"
    banco.Execute "CREATE TABLE IF NOT EXISTS GridCraftDemoProdutos(Codigo INTEGER PRIMARY KEY, Nome TEXT NOT NULL, Preco REAL NOT NULL)"
End Sub

Public Sub InserirProduto(ByVal codigo As Long, ByVal nome As String, ByVal preco As Double)
    Dim cmd As ADODB.Command, afetados As Long
    Set cmd = New ADODB.Command
    Set cmd.ActiveConnection = banco
    cmd.CommandText = "INSERT INTO GridCraftDemoProdutos(Codigo,Nome,Preco) VALUES(@codigo,@nome,@preco)"
    cmd.Parameters.Append cmd.CreateParameter("codigo", adInteger, adParamInput, 0, codigo)
    cmd.Parameters.Append cmd.CreateParameter("nome", adVarWChar, adParamInput, 128, nome)
    cmd.Parameters.Append cmd.CreateParameter("preco", adDouble, adParamInput, 0, preco)
    cmd.Execute RecordsAffected:=afetados, Options:=adExecuteNoRecords
    Range("E2").Value = afetados
End Sub

Public Sub CarregarProdutos()
    Dim rs As ADODB.Recordset, dados As Variant
    Set rs = New ADODB.Recordset
    rs.Open "SELECT Codigo,Nome,Preco FROM GridCraftDemoProdutos ORDER BY Codigo", banco, adOpenStatic, adLockReadOnly
    Range("E3").Value = rs.RecordCount
    Load Produtos
    Produtos.Lista.Clear
    If Not rs.EOF Then
        dados = rs.GetRows
        Produtos.Lista.Column = dados
    End If
    rs.Close
End Sub

Public Sub DemonstrarAdo()
    InicializarBanco
    banco.BeginTrans
    banco.Execute "DELETE FROM GridCraftDemoProdutos"
    InserirProduto 1, "Café d'água", 12.5
    InserirProduto 2, "Pão", 4
    banco.CommitTrans
    CarregarProdutos
    Produtos.Show vbModeless
End Sub

Public Sub AtualizarPreco()
    Dim cmd As ADODB.Command, afetados As Long
    Set cmd = New ADODB.Command
    Set cmd.ActiveConnection = banco
    cmd.CommandText = "UPDATE GridCraftDemoProdutos SET Preco=@preco WHERE Codigo=@codigo"
    cmd.Parameters.Append cmd.CreateParameter("preco", adDouble, adParamInput, 0, 15)
    cmd.Parameters.Append cmd.CreateParameter("codigo", adInteger, adParamInput, 0, 1)
    cmd.Execute afetados
    CarregarProdutos
End Sub

Public Sub ExcluirSegundoProduto()
    Dim cmd As ADODB.Command
    Set cmd = New ADODB.Command
    Set cmd.ActiveConnection = banco
    cmd.CommandText = "DELETE FROM GridCraftDemoProdutos WHERE Codigo=?"
    cmd.Parameters.Append cmd.CreateParameter("codigo", adInteger, adParamInput, 0, 2)
    cmd.Execute
    CarregarProdutos
End Sub
