# Multijogador em rede local: estudo e protótipo

Item 6.5 do [plano](plano.md): *"um protótipo com dois jogadores em rede local decide se entra na 1.x"*.

**Resposta curta:** entra na 1.x, por etapas, por este caminho. O protótipo já está na engine, só pela
linha de comando e marcado como experimento. Um jogo feito para dois jogadores no mesmo computador
funciona em dois computadores sem mudar nenhum script.

## Experimente

Os dois computadores precisam da mesma pasta do jogo (ou do mesmo jogo exportado).

```sh
cryo MeuJogo --host                  # no primeiro: mostra o endereço, por exemplo 192.168.0.10
cryo MeuJogo --join 192.168.0.10     # nos outros: até três
```

Num jogo exportado é igual: `MeuJogo --host` e `MeuJogo --join 192.168.0.10`. A porta é a 47470
(`--host=5000` e `--join 192.168.0.10:5000` usam outra); o firewall pode perguntar se o programa pode
receber conexões.

Para ter um jogo de dois jogadores: **Adicionar > Dois jogadores (tela dividida)** numa cena nova.

## Como funciona

- **O anfitrião roda o jogo inteiro**: scripts, física, inimigos. O que um convidado faz no teclado,
  no mouse ou no controle chega como mais um jogador, em `input.player(2)`. Para os scripts não há
  diferença entre um controle ligado no computador e um convidado na rede.
- **O convidado não roda scripts nem física.** Ele recebe, até 60 vezes por segundo, o que mudou na
  cena, e a mostra em tela cheia pela câmera do seu jogador.
- **Só vai pela rede o que mudou** desde o que aquele convidado já tem: posição, rotação e escala dos
  objetos que se mexeram; a aparência dos que mudaram, nasceram ou sumiram; e o que está sobre a tela
  (HUD, textos, música, vídeo, câmera). As animações vão uma vez, quando começam: cada lado as toca
  sozinho. Sons, efeitos e marcas vão quando acontecem.
- **A cena de partida é lida do disco nos dois lados.** Um número calculado dela diz se as duas cópias
  do jogo são iguais; se não forem, o convidado é avisado e não entra.
- **O convidado mostra o jogo um instante atrasado** (cerca de 20 ms numa rede boa), para que o próximo
  quadro já tenha chegado e o movimento seja contínuo. Esse atraso se ajusta sozinho à rede.
- **Nada na engine espera pela rede.** Quem não acompanha recebe menos quadros, e não quadros velhos.

### Por que este caminho

| Caminho | A favor | Contra |
| --- | --- | --- |
| **O anfitrião roda e os outros mostram** (escolhido) | Nenhum script muda; não há como os computadores discordarem; trapacear no convidado muda pouco | O convidado espera a ida e a volta para ver o que fez; o anfitrião não pode sair |
| Todos rodam o mesmo jogo, só os controles vão pela rede | Quase nenhum tráfego | A física e os scripts teriam de dar exatamente o mesmo resultado em Windows, Linux e macOS: o Rapier só promete isso num modo mais lento, a física clássica e os scripts não prometem, e uma diferença mínima cresce até virar dois jogos diferentes |
| Cada script diz o que sincronizar | O que grandes jogos usam; esconde a demora | Todo jogo teria de ser escrito para isso |

## Medidas

Feitas neste repositório, com `CRYO_MEASURE=1 cargo test -p cryo-editor online -- --nocapture`. São
duas cópias da engine no mesmo computador, a 60 quadros por segundo, com uma estrada de mentira entre
elas que atrasa cada pedaço. **Não foi testado entre dois computadores de verdade, nem em Wi-Fi.**

| Demora da rede, em cada sentido | De apertar a tecla até ver o personagem andar, no convidado |
| --- | --- |
| Nenhuma (mesmo computador) | 34 ms |
| 1 a 3 ms (parecido com uma rede com fio) | 34 ms |
| 10 a 20 ms (parecido com um Wi-Fi ruim) | 67 ms |
| 40 a 60 ms (parecido com a internet) | 134 ms |

| Jogo | Objetos | Dados por convidado | Trabalho do anfitrião por quadro |
| --- | --- | --- | --- |
| Ashen Keep | 217 | 39 KB/s | 0,26 ms |
| Outpost Kestrel | 132 | 37 KB/s | 0,17 ms |

Cada objeto que se move e gira custa 33 bytes por quadro: 500 caixas rolando ao mesmo tempo são cerca
de 1 MB/s, o que uma rede local leva sem esforço.

Os testes comparam os dois lados objeto por objeto (lugar, aparência e animação) durante o Ashen Keep e
o Outpost Kestrel, com gente entrando e saindo, troca de cena, cópias diferentes do jogo, mensagens
estragadas e rede lenta. O jogo com dois programas abertos ao mesmo tempo também foi visto na tela.

## O que ainda falta

Nada disto impede o caminho; é o trabalho que ele pede para deixar de ser um experimento.

1. **Tela para criar e entrar em um jogo**, dentro dos menus, com os jogos da rede aparecendo sozinhos.
   Hoje é só a linha de comando.
2. **Previsão do próprio personagem.** Até uns 70 ms a demora incomoda pouco; pela internet, o convidado
   precisa ver o seu personagem andar antes da resposta do anfitrião.
3. **O que é de um jogador só.** Os eventos `key_down`, as sequências de botões (QTE) e o RPG
   (inventário, talentos, barra de habilidades) são do primeiro jogador, como na tela dividida, e o
   convidado não vê a barra de habilidades.
4. **Scripts que saibam da rede**: eventos de quem entrou e saiu, e o nome de cada um.
5. **Internet.** Só funciona onde um computador alcança o outro. Fora da rede local seria preciso abrir a
   porta no roteador ou ter um servidor no meio, e a conversa não é cifrada nem tem senha.
6. **Detalhes**: quem entra no meio não ouve os sons repetidos que um script já tinha começado, e vê do
   começo um vídeo que já estava passando; quem se levanta depois de cair como boneco de pano aparece já
   de pé para o convidado.

## Segurança

- A engine só escuta a rede com `--host`, e só enquanto o jogo está aberto. Quem estiver na mesma rede
  pode entrar: use em redes de confiança.
- Tudo o que chega é tratado como vindo de um estranho: há limite para o tamanho e a quantidade de
  tudo, números precisam ser números, e uma mensagem sem sentido encerra a conexão.
- Um convidado só consegue mexer nos controles do seu jogador. Um anfitrião só consegue fazer o
  convidado mostrar arquivos que já estão na pasta do jogo dele: caminhos para fora dela são recusados,
  e nenhum script vai pela rede.

## Proposta para a 1.x

| Versão | O que entra | Esforço |
| --- | --- | --- |
| 1.1 | Criar e entrar em jogos pelos menus, com os jogos da rede local aparecendo sozinhos; eventos de quem entra e sai; teste entre computadores de verdade | M |
| 1.2 | Previsão do próprio personagem; RPG e QTE por jogador | G |
| Depois | Jogar pela internet (servidor de encontro, conversa cifrada) | G |
