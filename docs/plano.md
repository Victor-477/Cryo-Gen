# Plano de desenvolvimento da Cryo Engine

Escrito em 27/12/2026, depois de ler toda a engine, testar os recursos e corrigir os erros encontrados
(a lista está em [release-notes.md](release-notes.md)). Parte da versão 0.25.0-beta; as versões
de 0.26 a 0.30 estão prontas, e a 1.0.0-beta tem tudo da 1.0 menos a assinatura do app de macOS (6.1).

**Como ler.** Cada item diz o que falta hoje, o que fazer e quando está pronto. Tamanho relativo:
**P** (um ou dois arquivos), **M** (um módulo), **G** (vários módulos ou formato de arquivo novo).
"Melhoria" mexe em algo que já existe; "Novo" cria um recurso. ✅ marca o que já está pronto.

## A ordem, em resumo

| Versão | Tema | Por que nesta posição |
|---|---|---|
| **0.26** | Segurança do trabalho e edição rápida | É o que mais pesa no uso diário, e o formato de cena com versão precisa vir antes de qualquer mudança nele |
| **0.27** | Linguagem Cryo e editor de scripts | Todo jogo passa por aqui; o ganho de velocidade libera espaço para jogos maiores |
| **0.28** | Imagem | Aproxima o visual do que os modelos importados já trazem |
| **0.29** | Física, animação e áudio | Recursos de jogabilidade que os três exemplos hoje contornam com scripts |
| **0.30** | Mundos grandes e modelagem | Depende do desenho instanciado (0.28) e do desfazer novo (0.26) |
| **1.0** | Publicação | Assinatura, instaladores, formatos congelados |

Se só der para fazer cinco coisas, sugiro: **1.1** (salvamento automático), **1.2** (seleção múltipla),
**1.3** (encaixe na grade), **2.1** (linguagem mais rápida) e **2.2** (autocompletar).

---

## 0.26: segurança do trabalho e edição rápida

| # | Item | Hoje | O que fazer | Pronto quando | Tam. |
|---|---|---|---|---|---|
| 1.1 ✅ | **Salvamento automático** (novo) | O editor pergunta antes de fechar com trabalho não salvo, mas uma queda de energia perde tudo desde o último Ctrl+S | Cópia da cena e do script aberto a cada 2 minutos em `.cryo/autosave`; oferecer a recuperação ao abrir | Um teste mata o editor com mudanças e as recupera na abertura seguinte | M |
| 1.2 ✅ | **Seleção múltipla** (novo) | Só um objeto por vez (`selected: Option<u64>`) | Ctrl/Shift+clique e retângulo na Cena; mover, girar, duplicar, apagar e agrupar juntos; Inspetor edita o que é comum | Mover 10 objetos é um único passo de desfazer | G |
| 1.3 ✅ | **Encaixe** (novo) | Mover, girar e escalar são sempre livres | Ctrl ao arrastar encaixa em 0,5 m / 15° / 0,1 (ajustável); "encostar no chão"; alinhar | Peças de parede de 2 m se juntam sem fresta | P |
| 1.4 ✅ | **Desfazer por diferenças** (melhoria) | Cada passo guarda a cena inteira em JSON, até 200 (Ashen Keep: 240 KB × 200 ≈ 48 MB), e compara a cena toda a cada quadro parado | Guardar só as entidades que mudaram; marcar mudanças em vez de comparar; dar nome aos passos | Mesmo comportamento nos testes atuais, com memória proporcional ao que mudou | M |
| 1.5 ✅ | **Formato com versão** (melhoria) | Cenas, prefabs e saves não dizem a versão que os escreveu | Campo `version` e uma função de conversão por mudança de formato; aviso ao abrir algo mais novo que o editor | Cenas da 0.25 abrem por um conversor testado | P |
| 1.6 ✅ | **Edição de prefab isolada** (melhoria) | Prefabs são editados por uma cópia dentro de uma cena | Duplo clique abre o prefab sozinho, com botão de voltar; salvar aplica em todas as cópias | Editar um prefab sem ter uma cena com ele | M |
| 1.7 ✅ | **Projeto com cena inicial** (melhoria) | A exportação usa a cena que estiver aberta | `project.json`: título, ícone, versão, cena inicial; janela "Configurações do projeto" | Exportar com qualquer cena aberta gera o mesmo jogo | P |
| 1.8 ✅ | **Exportação por linha de comando** (novo) | Só pelo menu | `cryo Projeto --export pasta [--runtime cryo.exe]`, com código de saída | O CI exporta os três exemplos | P |
| 1.9 ✅ | **CI mais completo** (melhoria) | Testa só na `main` e em pull requests, e nunca abre a janela | Abrir os exemplos com Xvfb por alguns segundos no Linux; rodar passeios aleatórios com sementes novas toda noite | Uma tela preta ou um erro no log reprova o CI | P |

## 0.27: linguagem Cryo e editor de scripts

| # | Item | Hoje | O que fazer | Pronto quando | Tam. |
|---|---|---|---|---|---|
| 2.1 ✅ | **Interpretador mais rápido** (melhoria) | Percorre a árvore do script e procura variáveis pelo nome. As listas curtas desta rodada renderam de 7% a 43% | Etapa 1: resolver variáveis e campos para posições na carga. Etapa 2: bytecode, se a etapa 1 não bastar | Etapa 1 reduz os quatro testes de velocidade pela metade, com os mesmos 33 testes passando | G |
| 2.2 ✅ | **Autocompletar** (novo) | O editor colore e aponta erros, mas não sugere | Sugestões de funções, membros de `self`/`scene`/`input`, campos e eventos, com a ajuda de cada um | Digitar `self.` lista os membros com descrição | M |
| 2.3 ✅ | **Buscar e substituir** (novo) | Não há busca no editor de scripts | Ctrl+F no arquivo, Ctrl+Shift+F no projeto, ir para a linha, ir para a definição | Achar um evento em todos os scripts e abrir na linha | P |
| 2.4 ✅ | **Erros em português** (melhoria) | A interface tem dois idiomas; os erros de script, só inglês | Mensagens por código, traduzidas no editor | Trocar o idioma troca os erros | M |
| 2.5 ✅ | **Pontos de parada que acompanham o texto** (melhoria) | O ponto fica no número da linha: inserir uma linha acima o desloca | Ajustar ao editar; pontos condicionais (`vida < 10`) | Inserir linhas não muda onde o jogo para | P |
| 2.6 ✅ | **Mais eventos e propriedades** (novo) | Não há `on destroy`; `forward` e `position` de um filho são locais | `on destroy`, `world_position`, `world_forward`, módulo compartilhado entre scripts (`use "scripts/util.cryo"`) | Os exemplos deixam de repetir funções auxiliares | M |
| 2.7 ✅ | **Recarregar durante o Play** (novo) | Mudar um script exige parar e recomeçar | Ao salvar, trocar o código e manter os valores dos campos | Ajustar um pulo sem sair do Play | M |

## 0.28: imagem

| # | Item | Hoje | O que fazer | Pronto quando | Tam. |
|---|---|---|---|---|---|
| 3.1 ✅ | **Mapas de material completos** (melhoria) | Os mapas de oclusão, de emissão e de aspereza/metal dos glTF são ignorados | Ler os três e usá-los por pixel | Os modelos de exemplo da Khronos ficam como na referência | M |
| 3.2 ✅ | **Sombras em cascata** (melhoria) | Um mapa só para o sol: perto fica borrado ou longe fica sem sombra | 3 ou 4 cascatas com transição | Sombra nítida a 2 m e presente a 100 m na mesma vista | M |
| 3.3 ✅ | **Desenho instanciado** (melhoria) | Cada objeto é uma chamada de desenho, mesmo quando é cópia | Agrupar por malha e material | 5 000 cópias de uma árvore em poucas chamadas (medido no Profiler) | M |
| 3.4 ✅ | **Mais luzes** (melhoria) | 16 luzes locais por vista, 16 blocos de sombra | Luzes por região da tela; sombras estáticas guardadas | 100 tochas visíveis sem luz piscando ao andar | G |
| 3.5 ✅ | **Transparência ordenada e partículas suaves** (melhoria) | Malhas translúcidas não são ordenadas entre si; partículas cortam em linha reta nas paredes | Ordenar as malhas por distância; suavizar as partículas pela profundidade | Dois vidros, um atrás do outro, ficam certos dos dois lados; fumaça atravessa uma parede sem aresta | P |
| 3.6 ✅ | **Suavização de bordas temporal** (novo) | Só MSAA, que não cobre brilhos nem folhas | TAA com opção nas Configurações gráficas | Grades e folhas param de cintilar | M |
| 3.7 ✅ | **Decalques** (novo) | Marcas de tiro e sangue exigem malhas à mão | Componente Decalque projetado | O Outpost marca as paredes com tiros | P |

## 0.29: física, animação e áudio

| # | Item | Hoje | O que fazer | Pronto quando | Tam. |
|---|---|---|---|---|---|
| 4.1 ✅ | **Plataformas que carregam personagens** (melhoria) | Cada plataforma empurra quem está em cima com um script (`MovingPlatform.cryo`) | O personagem herda o movimento do chão, também ao girar | A plataforma da Frostpeak leva o jogador sem esse código | P |
| 4.2 ✅ | **Exemplos no Rapier** (melhoria) | Cenas novas usam Rapier; os três exemplos, a física clássica | Migrar os exemplos; manter a clássica só para projetos antigos | Os testes de jogo passam com Rapier | M |
| 4.3 ✅ | **Boneco de pano** (novo) | A morte é sempre uma animação | Corpos e juntas gerados do esqueleto, ligados por script | Um esqueleto da Ashen Keep cai escada abaixo | M |
| 4.4 ✅ | **Expressões faciais (morph targets)** (novo) | glTF e FBX com morph são lidos sem ele | Ler, misturar por script e na linha do tempo | Um rosto fala em uma cutscene | M |
| 4.5 ✅ | **Clipes FBX avulsos** (melhoria) | Animações do Mixamo sem malha não entram em outro modelo | Importar o clipe e ligar os ossos pelo nome | Baixar "without skin" e usar no personagem | P |
| 4.6 ✅ | **Prévia da linha do tempo que se desfaz** (melhoria) | A prévia move os objetos da cena de verdade | Restaurar a cena ao sair da prévia | Tocar e sair não marca a cena como alterada | P |
| 4.7 ✅ | **Áudio com espaço** (melhoria) | `audio.play_at` aplica distância e lado só ao começar | Fontes que acompanham o objeto, eco por zona, canais no Inspetor | Um inimigo que passa muda de lado enquanto rosna | M |
| 4.8 ✅ | **Vários controles** (novo) | Só o primeiro controle conectado é lido | `input.player(2)` e tela dividida | Dois jogadores na mesma cena | M |

## 0.30: mundos grandes e modelagem

| # | Item | Hoje | O que fazer | Pronto quando | Tam. |
|---|---|---|---|---|---|
| 5.1 ✅ | **Pintura de terreno** (melhoria) | Duas texturas escolhidas pela inclinação | Pincel com até 8 camadas e pintura de grama e árvores (usa 3.3) | Um caminho de terra pintado na grama | M |
| 5.2 ✅ | **Carregar o mundo por partes** (novo) | A cena inteira fica na memória | Cenas aditivas (`scene.add`) carregadas em segundo plano pela distância | Andar entre duas áreas sem tela de carregamento | G |
| 5.3 ✅ | **Navegação por blocos** (melhoria) | A área é calculada inteira; porta que abre exige recalcular tudo | Blocos recalculados ao mudar; ligações para pular e descer | Uma porta aberta no jogo vira caminho | G |
| 5.4 ✅ | **Editor de UV** (novo) | As coordenadas vêm de projeções | Costuras, desdobrar e uma janela para mover as ilhas | Texturizar uma caixa como se fosse papelão aberto | G |
| 5.5 ✅ | **Booleanas que mantêm UV** (melhoria) | O resultado perde as coordenadas e pode deixar lascas finas | Interpolar UV nos cortes; limpar faces degeneradas | Furar uma parede texturizada sem refazer a textura | M |

## 1.0: publicação

| # | Item | Pronto quando | Tam. |
|---|---|---|---|
| 6.1 | **App do macOS assinado e autenticado** (precisa de uma conta paga da Apple) | Abre com duplo clique | P |
| 6.2 | ✅ **Instaladores e atualização** | Instalador no Windows, AppImage no Linux e aviso de versão nova | M |
| 6.3 | ✅ **Formatos e linguagem congelados** | Projetos da 1.0 abrem em toda 1.x, com testes que guardam projetos antigos | M |
| 6.4 | ✅ **Tradução dos jogos** | Tabela de textos por idioma, usada em menus, HUD e scripts | M |
| 6.5 | ✅ **Multijogador** (estudo) | Um protótipo com dois jogadores em rede local decide se entra na 1.x: [entra](multijogador.md), em etapas a partir da 1.1 | G |

### O que separa a 1.0.0-beta da 1.0

1. **Assinar o app de macOS** (6.1): depende de uma conta paga da Apple.
2. **Provar em máquinas de verdade**: placas de vídeo NVIDIA, AMD, Intel e Apple, caixas de som, controles de
   várias marcas e dois computadores numa rede. Até aqui o desenho foi conferido por software, o som em
   arquivo e os controles com gravações.
3. **Guardar um projeto feito pela 1.0** entre os antigos (`testdata/old`), para as próximas versões o abrirem.

### Depois da 1.0

O multijogador entra em etapas: na 1.1, criar e entrar em jogos pelos menus; na 1.2, a previsão do próprio
personagem e RPG por jogador ([detalhes](multijogador.md#proposta-para-a-1x)).

Fora do plano por enquanto: versão web (o Rapier e o egui permitem, mas o desenho usa OpenGL de
desktop), celular e consoles.

---

## Riscos

- **2.1 (linguagem)** pode mudar o comportamento sem querer. Manter os dois interpretadores lado a
  lado nos testes até o novo dar o mesmo resultado nos três jogos.
- **1.4 (desfazer)** e **1.2 (seleção)** mexem no mesmo código: fazer 1.4 primeiro.
- **4.2 (Rapier nos exemplos)** mudava a sensação dos pulos: o controlador de personagem do Rapier perdia
  passos no chão plano. A engine agora tem o seu (`walker.rs`), e um teste compara corrida, parada e
  pulos nas duas físicas (diferença de até 3 cm).
- **Windows e macOS** só são testados pelo CI. O que depende de placa de vídeo (3.x) precisa ser visto
  em um computador de verdade: aqui a engine só rodou com desenho por software.

## Pequenas pendências já conhecidas

- O indicador mostra cerca de 1 fps com o editor parado (ele só redesenha quando algo muda): trocar por "parado".
- O Inspetor lista os arquivos do projeto várias vezes por quadro: guardar a lista até algo mudar.
- A busca de caminhos por grade (`nav.rs`) só enxerga 120 m; a área calculada não tem esse limite.
- O `egui_dock` 0.21.1 dá o mesmo identificador às barras de rolagem de duas janelas flutuantes
  (contornado na engine): relatar ao projeto.
