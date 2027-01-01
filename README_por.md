<!-- =============================================================================
EH3D-SERVER
Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
GPL-3.0-or-later - see LICENSE
============================================================================= -->

<p align="center">
  <img src="images/EH3D_BANNER.svg" alt="EH3D-SERVER banner" width="100%">
</p>

# <img src="images/brand/png/icon-64.png" alt="" width="40" height="40" align="absmiddle"> EH3D-SERVER

<p align="center"><a href="README.md">🇺🇸 English</a> | <a href="README_spa.md">🇪🇸 Español</a> | <a href="README_fra.md">🇫🇷 Français</a> | <a href="README_ita.md">🇮🇹 Italiano</a> | <a href="README_deu.md">🇩🇪 Deutsch</a> | <a href="README_zho.md">🇨🇳 中文</a> | <a href="README_jpn.md">🇯🇵 日本語</a> | 🇵🇹 <b>Português</b></p>

### O centro dos programas EH3D: recebe trabalhos do DRILLPRO, do ROUTEPRO e dos clientes futuros, planeia-os, executa-os na máquina através do seu nó e conta a todos como correm

<p align="center">
  <img src="https://img.shields.io/badge/License-GPL%203.0--or--later-blue.svg" alt="GPL 3.0 or later">
  <img src="https://img.shields.io/badge/Stack-Rust-DEA587.svg" alt="Rust">
  <img src="https://img.shields.io/badge/Languages-8-00E5FF.svg" alt="Languages">
  <img src="https://img.shields.io/badge/Version-0.5.0-0f6cbd.svg" alt="Version">
  <img src="https://img.shields.io/badge/Maturity-functional-4CAF50.svg" alt="Maturity">
</p>

---

**Verificação de honestidade - o que funciona hoje:** um servidor em Rust (axum) com interface REST e websocket que guarda utilizadores, máquinas e trabalhos, planeia um trabalho de furação ou de fresagem (furos e trajetórias, ou um ficheiro Excellon ou HP-GL com a sua tabela de ferramentas) com as bibliotecas do EH3D-DRILLPRO e do EH3D-ROUTEPRO, mostra uma pré-visualização e executa-o numa máquina através do seu EH3D-NODE-BUNGARD ou num simulador, com os diálogos do operador, uma paragem e cada alteração comunicada à medida que acontece. 1902 testes correm num computador, os trabalhos contra o simulador. **Ainda nada correu numa máquina real através dele**, não termina TLS e dos clientes além dos programas, o EH3D-STUDIO existe (nunca experimentado com uma máquina real) e a app Android e o painel junto à máquina ainda não existem. É também o servidor de toda a aplicação do EH3D, com quatro serviços comuns (um armazém de projetos, catálogos partilhados, plugins de máquina com uma fila de trabalhos e um fluxo de eventos, e um início de sessão único); só correm nos testes e nenhuma aplicação os usa ainda.

---

> **Estado de segurança (safety) e de segurança informática:** isto não é um sistema de segurança (safety). Um trabalho nunca arranca sozinho: arranca-o uma pessoa com o papel de operador, um trabalho de cada vez numa máquina, e o planeamento recusa furos e trajetórias fora da mesa e ferramentas em falta ou fora de gama. Cada pedido precisa de um token (um observador lê, um operador executa trabalhos, um administrador gere utilizadores, tokens e máquinas); as palavras-passe guardam-se como hashes Argon2, os tokens de sessão e de programa só como SHA-256, e o token de um nó nunca é mostrado pela API. O servidor é para a casa ou uma VPN para ela: ponha HTTPS à frente antes que algo de fora lhe chegue. A paragem da máquina não depende só do servidor: o nó pára sozinho quando a sua ligação se cala. O projeto é independente: não é feito, aprovado nem apoiado pela Bungard Elektronik.

## 📋 Num relance

| | |
|---|---|
| Versão | `0.5.0` |
| Maturidade | Funcional |
| Testes | 1902 |
| Tecnologias | Rust (axum, tokio) |
| Em hardware real | Não: testado contra o simulador; ainda nada correu numa máquina real através do servidor |

**Ir para:** [Visão geral](#-visão-geral) · [Arquitetura](#-arquitetura) · [Início rápido](#-início-rápido) · [Testes](#-testes) · [Estrutura](#-estrutura-do-repositório) · [Relacionados](#-projetos-relacionados)

## 🚦 Estado do projeto

Cada linha é uma parte deste repositório e a luz diz até onde chega hoje. É escrita com o que o repositório consegue demonstrar (testes, compilações, execuções), não com o que está previsto.

🟢 Feito e verificado · 🟡 Funciona, com limites conhecidos · 🟠 Feito a meio ou ainda por verificar · 🔴 Por fazer ou a não funcionar

| Área | Estado | O que significa aqui |
|---|---|---|
| Software | 🟡 | Um servidor em Rust (axum) guarda utilizadores, máquinas e trabalhos, planeia trabalhos de furação e fresagem com as bibliotecas do EH3D-DRILLPRO e do EH3D-ROUTEPRO, mostra uma pré-visualização e executa o trabalho com diálogos de operador e uma paragem. |
| Testes | 🟡 | Passam 1902 testes (`cargo test`): 946 nos módulos e 956 sobre a interface de ponta a ponta, com trabalhos no simulador (55 em `tests/api.rs`, 7 com os programas reais em `tests/programs.rs`). |
| Interface para clientes (API) | 🟡 | Os pedidos REST e os eventos websocket estão descritos em `docs/API.md` (as rotas também no contrato OpenAPI `docs/openapi.yaml`) e cobertos pelos testes; até agora só a ligação ao servidor dos próprios programas os usa. |
| Serviços comuns | 🟠 | O armazém de projetos, os catálogos partilhados, os plugins de máquina com a sua fila e os seus eventos e o início de sessão único correm nos testes num computador; nenhuma aplicação os usa ainda, nada correu numa máquina real pela fila e os catálogos não foram carregados com os dados reais dos seus programas. |
| Clientes | 🔴 | O EH3D-STUDIO e a app Android usam-no (nenhum experimentado com uma máquina real); a app iOS e os painéis táteis junto às máquinas estão em desenvolvimento e não correram em hardware. |
| Segurança | 🟡 | Cada pedido precisa de um token com um de três papéis, as palavras-passe são hashes Argon2 e as palavras-passe erradas são abrandadas; o servidor não termina TLS (ponha HTTPS à frente) e não teve revisão independente. |
| Hardware real | 🟠 | Os trabalhos só correram contra o simulador: nada correu numa máquina real através do servidor. |
| Instalação | 🟠 | Uma unidade systemd e `docs/DEPLOY.md` descrevem o serviço na CM5; este repositório não regista nenhuma instalação como feita. |
| Integração | 🟠 | Planeia com as mesmas bibliotecas do EH3D-DRILLPRO e do EH3D-ROUTEPRO (as suas pastas têm de estar junto a esta) e fala com a ligação do EH3D-NODE-BUNGARD, que só alcançou através do simulador. |
| Documentação | 🟡 | README em oito idiomas, a referência da API e o guia para o executar como serviço. |

## 🎯 Visão geral

* Os **trabalhos**: um trabalho de furação (furos e ferramentas, ou um ficheiro `.NCD` com a sua tabela de ferramentas) ou de fresagem (trajetórias e ferramentas, ou um ficheiro `.PLT` com a sua tabela de ferramentas), planeado com as bibliotecas dos programas, de modo que o cliente desenha e a máquina faz exatamente o mesmo; recusado com um código quando um furo fica fora da mesa ou falta uma ferramenta.
* **Trabalhos de G-code livre:** um trabalho `kind: gcode` leva o texto de um programa; o servidor limpa-o (sem comentários nem comandos de definições do controlador), avalia o seu `S` e o seu `F` contra o fuso da máquina e executa-o linha a linha no simulador ou num controlador GRBL numa porta série do servidor (`connection.kind = grbl`, uma compilação com `--features serial`). O trabalho pode ser pausado (`pause`), libertado (`resume`) e parado (`cancel`). Uma paragem retém o movimento e só reinicia o controlador quando este diz que a máquina está parada. Um trabalho parado continua a partir da linha a que chegou, depois da confirmação do operador: sobe a uma altura segura, arranca a fresa e espera o seu tempo, vai ao ponto, desce e prossegue. Antes de voltar a ligar a fresa ou o laser, o trabalho pergunta uma segunda vez, com a sua própria pergunta, a menos que a máquina esteja declarada com fresa (`tool_head`); um laser só é ligado quando a cabeça está de novo sobre o ponto. Antes de a ferramenta voltar a descer para a peça, com a cabeça sobre o ponto e a fresa que o programa tinha ligada já a rodar, todas as máquinas que não estejam declaradas com laser perguntam mais uma vez, com a sua própria pergunta (`pause.plunge`). Se o estado do controlador ou a posição não forem certos, é recusado com o motivo. Experimentado só no simulador, nunca num controlador GRBL real. Um programa que o controlador leria de forma diferente do servidor (uma palavra ilegível ou repetida, um comando do controlador no meio de uma linha, código depois de `M2`/`M30`, uma espera pelo operador com a fresa a rodar) é recusado com a linha e o motivo.
* A **pré-visualização**: o trabalho na ordem em que a máquina o faz, as ferramentas com a sua contagem, a caixa envolvente, uma estimativa do tempo e o elemento em que cada furo termina - o que um ecrã precisa para desenhar a placa e seguir o trabalho.
* A **execução**: um trabalho está pronto até uma pessoa o arrancar; corre na biblioteca dos programas (o handshake, o armamento, a referência, os furos, a paragem), espera nos diálogos do operador (mudar a ferramenta, confirmar o fuso) até alguém confirmar, e pode ser parado; a máquina pára com os drivers desligados.
* As **máquinas**: de cada uma, como chegar a ela (um EH3D-NODE-BUNGARD pela rede, ou o simulador), o texto dos seus ficheiros de configuração e os valores afinados nela, de modo que a calibração de uma máquina vive num só sítio para todos os clientes.
* A **frota e as estações**: cada máquina pertence a uma estação (a bancada, a sala, a oficina) e `GET /api/v1/fleet` responde por todas de uma vez, agrupadas por estação, com o que cada uma faz (livre, ocupada, à espera do operador), o seu trabalho com o progresso e o número de trabalhos prontos; as máquinas trabalham ao mesmo tempo, um trabalho em cada uma.
* As **pessoas e os programas**: utilizadores com três papéis, tokens para programas mostrados uma só vez, um abrandamento perante palavras-passe erradas e um código de configuração na consola para o primeiro administrador.
* Os **eventos**: um websocket que envia cada alteração de um trabalho à medida que acontece.
* O **serviço**: um binário e um pequeno ficheiro de texto de definições, na porta 18200 por omissão (não a do ARMOR nem a do HYDRA-UMC), com uma unidade systemd para a CM5.
* **Previsto, ainda por construir**: HTTPS no próprio servidor e o uso dos LED do nó e do seu buffer para terminar um trabalho retido quando o servidor desaparece.
* **Uma simulação em seco do plano exato e verificações de bom senso na vista de cada trabalho:** os passos de um trabalho de furação ou fresagem são seguidos no papel, como a unidade de controlo os lê, e a vista traz `dry_run` (até onde vai cada eixo desde os fins de curso, onde acaba o plano, os passos e os segundos) e `warnings` (uma unidade provavelmente errada, um trabalho maior do que a mesa, uma escala diferente de 1). Um plano que leva um eixo além do curso do ficheiro da máquina é recusado com `outside_course`, ou apenas listado quando o ajuste da máquina diz `dry_run = warn`; `dry_run_margin_mm`, `sanity_tiny_mm` e `sanity_far_mm` são chaves do mesmo ajuste. A medição e o resumo vêm de `eh3d-summary` em EH3D-COMMON, de modo que todos os programas dizem o mesmo.
* **O raio da fresa nos trabalhos de fresagem:** quando o ajuste de uma máquina indica o diâmetro da sua fresa (`cutter_mm`, `cutter_mm_tN`), um ficheiro de traçado é cortado com a compensação do EH3D-ROUTEPRO (contornos para fora, recortes para dentro, trajetórias abertas como desenhadas, recusado se a fresa não couber) e a vista mostra o percurso que é realmente cortado. As trajetórias enviadas já calculadas ficam como são enviadas, salvo se o pedido disser `compensate_paths`. Sem diâmetro nada muda. Não experimentado numa máquina.
* **Algumas definições podem ser alteradas num cliente:** um administrador escreve com `PUT /api/v1/settings/values` as definições que não podem aliviar nenhuma proteção (histórico mantido, consultas, as tarefas de cálculo) e, só para um valor mais restritivo (mais baixo), os limites (tamanhos, quantidades e tempos do que o servidor aceita: um valor mais alto é recusado com `setting_not_stricter`); os comentários de `server.cfg` mantêm-se, a alteração fica na auditoria e é preciso reiniciar. `settings_write = false` desliga-o; a unidade systemd deixa o servidor escrever na pasta das suas definições (`docs/DEPLOY.md`). Ainda nenhum cliente o usa.
* **Os quatro serviços comuns, para toda a aplicação do EH3D:** um **armazém de projetos** (ficheiros com todas as versões guardadas e verificadas, `If-Match` para que duas pessoas nunca se sobrescrevam, um bloqueio de edição, importação e exportação do contentor `.eh3dproj`), **catálogos partilhados** (materiais, ferramentas, perfis de máquina, bibliotecas e a base de componentes, com pesquisa e `ETag`), **plugins de máquina** (qualquer tipo de máquina atrás de uma só interface, uma fila de trabalhos com histórico, um fluxo de eventos do servidor e notificações) e **um único início de sessão** (a aplicação e o papel como dados da sessão, sessões que se podem listar e terminar, uma política de palavras-passe e de bloqueio). Ver [docs/SERVICES.md](docs/SERVICES.md).
* **Revisões retiradas:** o proprietário ou um administrador pode retirar uma revisão de um projeto sem apagar o seu ficheiro, e repô-la mais tarde. Fica registado quem e quando, não é mostrada salvo a pedido e não se pode criar nada de novo a partir dela.

## 🧩 Papel no EH3D

O EH3D-SERVER é o centro da família EH3D: os programas enviam-lhe os seus trabalhos, fala com as máquinas através dos seus nós, e os outros clientes veem e enviam os mesmos trabalhos pela mesma interface. Usa as bibliotecas do [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO) e do [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO) e fala com o [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD).

## 🏛️ Arquitetura

<p align="center">
  <img src="images/architecture.svg" alt="Arquitetura de EH3D-SERVER: quem o usa, o que contém e de que depende" width="100%">
</p>

Como as partes deste repositório se encaixam: quem o usa, o que contém e de que depende. A imagem é desenhada a partir de `docs/architecture.json` e verificada com o código.

## ✨ Funcionalidades

* **Uma pré-visualização que é o plano:** a pré-visualização e a execução real saem do mesmo planeamento, por isso o que o cliente desenha é o que a máquina faz.
* **Um trabalho nunca arranca sozinho:** é criado pronto e só um operador o arranca; um trabalho de cada vez numa máquina (`409 machine_busy`).
* **Diálogos do operador pela rede:** o trabalho pára na mudança de ferramenta e na confirmação do fuso até um cliente confirmar.
* **Um trabalho de furação ou fresagem pode ser posto em pausa (experimentado apenas no simulador, não numa máquina):** `pause` pára-o no fim do furo ou percurso em curso, com a cabeça afastada da peça. Se a pausa parou o fuso (`pause_spindle = stop`), uma resposta que indica a sua pergunta volta a arrancá-lo e uma segunda deixa a cabeça continuar; nada as confirma sozinho.
* **O fim de uma pausa no laser confirma-se à parte:** ao retomar, o controlador volta a ligar o feixe; por isso, numa máquina com `tool_head: "laser"`, o primeiro retomar apenas pergunta e o trabalho continua quando uma pessoa confirma essa pergunta indicando-a (`grbl_laser_pause_confirm`, ligado por predefinição). Testado apenas no simulador, não numa máquina.
* **Pontes, perfuração e ajuste de um trabalho laser em curso (desligado por predefinição, só simulador, não testado numa máquina):** com `laser_vector_bridges`, um corte de um trabalho vetorial pode deixar pontes ou traços sem cortar; com `laser_live_adjust`, uma pessoa pode mudar a potência e a velocidade de um trabalho em curso (`POST /work/machines/{id}/laser/adjust`), nunca além dos limites do servidor (`laser_live_adjust_power_max_pct` e `laser_live_adjust_speed_min_pct`: por predefinição a potência só se baixa e a velocidade só se sobe) nem dos da máquina.
* **Largura do corte, trama e registos partilhados de PNP e LASER (apenas no simulador, não experimentado numa máquina):** com `laser_vector_shape` (desligado de origem) um corte vetorial pode compensar a largura do feixe e uma gravação pode preencher as suas formas fechadas, dentro dos mesmos limites de potência, avanço e mesa; o servidor guarda também as fases das placas de pick-and-place e os resultados dos ensaios de material a laser (apenas registos: nada se move).
* **Eventos em direto:** um websocket comunica cada alteração de um trabalho à medida que acontece, com os resumos dos trabalhos ao ligar.
* **Calibração num só sítio:** os ficheiros de configuração e os valores afinados de cada máquina ficam no servidor, por isso todos os clientes planeiam com os mesmos números.
* **Um trabalho que corria quando o servidor parou é marcado como falhado:** ninguém sabe onde estava a máquina, por isso nada retoma sozinho.
* **Ficheiros duradouros:** os utilizadores, os tokens, as máquinas e os trabalhos são ficheiros JSON escritos através de um ficheiro temporário que é descarregado para o disco antes de substituir o antigo, e depois descarrega-se a pasta; o ficheiro substituído é guardado uma vez como `<nome>.bak`. Um ficheiro danificado continua a ser um erro, nunca um reinício silencioso do zero, mas se a cópia estiver boa o erro nomeia-a e diz como recuperar (copiá-la por cima do ficheiro); nunca é carregada sozinha.
* **Atualizações a partir do GitHub:** com `updates_dir` o servidor oferece a um administrador a verificação das últimas versões de si próprio e do EH3D-STUDIO e a sua atualização (`/api/v1/updates`); um pequeno ajudante lançado pelo systemd (`deploy/eh3d-update.py`) descarrega, verifica o SHA-256 de cada ficheiro, recusa um arquivo com nomes fora da sua pasta, substitui a pasta instalada (a anterior fica como `.previous`) e reinicia o serviço. Exige uma assinatura: a máquina precisa do ficheiro `/etc/eh3d-update.signers` e a versão tem de publicar a assinatura OpenSSH (`.sig`) de cada ficheiro, que tem de verificar; sem o ficheiro, ou sem uma `.sig` válida, não se instala nada. Uma versão posterior à última publicada sem ela precisa também da sua ficha, `eh3d-release.json` (repositório, versão, e nome, arquitetura e SHA-256 de cada ficheiro), assinada da mesma forma: não se instala nada se faltar, se for assinada por outra chave ou se não corresponder ao que foi descarregado. A instalação verificada apenas pelo hash tem de ser permitida de propósito (o interruptor `update_allow_unsigned` da página de segurança do Studio, `require_signature` nas definições do auxiliar ou a sua opção `--allow-unsigned`), e mesmo assim uma assinatura publicada tem de verificar. Substitui-se a si próprio pela cópia que vem na versão. Foi testado com o GitHub e o systemd substituídos por simulações, nunca numa instalação real. Um administrador também pode repor a versão que a última atualização deixou para trás e limpar o histórico das atualizações.
* **Operação:** o SIGTERM (`systemctl stop`) pára as máquinas em funcionamento e depois o servidor, por ordem; a unidade systemd está reforçada (`UMask=0077`, grupo `dialout`, sem pastas pessoais, sem novos privilégios); `GET /api/v1/health` dá a versão, a revisão da interface e `ok` ou `degraded` (um disco cheio ou só de leitura, ou um pânico que envenenou um bloqueio, o que o servidor agora supera), e mais a quem iniciou sessão; um temporizador noturno copia a pasta de dados (`deploy/eh3d-backup.py`); `deploy/Caddyfile.example` e `docs/DEPLOY.md` dão HTTPS com o Caddy. Estes ficheiros são testados como ficheiros, nunca na CM5.
* **Estado, suporte e cópia de segurança:** um administrador vê o processador, a memória, o disco e a temperatura do computador, descarrega um pacote de suporte sem nomes, endereços nem segredos e, com `backup_enabled`, faz uma cópia cifrada da pasta de dados e repõe-na no arranque seguinte (`/api/v1/system`). Experimentado apenas nos testes.
* **Quem tem de comprovar mais:** um acesso a partir de um posto registado pede o código da autenticação em dois passos, a não ser que esse posto tenha autorização para não o pedir (desligado por omissão); a cópia de segurança volta a pedir a palavra-passe e o código; um ficheiro `.eh3d` com código-fonte só é descarregado por um administrador; as palavras-passe de um pacote de fábrica só viajam por HTTPS ou a partir do computador do servidor. Criar um utilizador, definir uma palavra-passe, subir uma função, criar ou renovar um token e retirar a autenticação em dois passos a outra pessoa também pedem a palavra-passe da conta (e o código, com a autenticação em dois passos ativa; ninguém é obrigado a ativá-la); um token de programa não faz nada disto, a não ser que `tokens_manage_accounts` esteja ativado (desligado por omissão). O Studio e as aplicações móveis têm de seguir estas regras ([docs/CLIENT_SYNC.md](docs/CLIENT_SYNC.md)). Experimentado apenas nos testes.
* **O nó da cabeça de furação através do servidor:** quando a configuração de uma máquina indica o nó (`head_address`, `head_token`), o servidor reencaminha o seu estado (`GET /api/v1/machines/:id/head/status`), a sua câmara como MJPEG (`.../head/stream`, com o token no endereço para um navegador) e uma medição da mesa (`POST .../head/measure`, operador), para que um programa noutra rede lhe chegue com o mesmo acesso. Testado com um nó simulado, nunca com um real.
* **As versões dos nós, só leitura:** com `node_versions_enabled`, `GET /api/v1/nodes/versions` põe ao lado de cada nó de alimentadores, de cabeça e da cabeça de furação a versão que indica e a esperada em `server.cfg`, e assinala os antigos e os que não indicam nenhuma. Esta rota só lê. Desligado de origem; experimentado só com nós em memória.
* **Atualizar os nós de furação, desligado de origem:** com `node_update_enabled` um administrador envia do servidor para um nó de furação uma imagem de firmware assinada, confirmando de cada vez com a palavra-passe da sessão (e o código do segundo passo) e com a máquina parada; cada nó tem a sua própria chave, gerada pelo servidor e mostrada uma única vez, e é contactado por HTTP ou por HTTPS confiando apenas no certificado cuja impressão digital foi confirmada por uma pessoa (`docs/NODE_UPDATE.md`). Experimentado só com um nó em memória, nunca num nó real.
* **A verificação de qualidade com a câmara da cabeça:** o servidor liga o anel de LEDs, tira uma foto ao nó, julga-a com o analisador da oficina (o perfil de cada máquina é guardado pelo servidor), faz o anel dizer como correu (verde, ou vermelho a piscar) e guarda a última verificação para que o ecrã junto à máquina e os telemóveis a mostrem: `GET/POST .../head/light`, `GET .../head/snapshot`, `POST/GET .../head/inspect`, `GET/PUT .../head/inspect/profile` e `POST .../head/inspect/calibrate`.
* **O fuso da máquina:** `GET` e `PUT /api/v1/machines/:id/spindle` dizem que fuso a máquina leva (`original` ou `vfd`) e os seus limites (rotações, avanço de corte, avanço de penetração, broca mais grossa); um trabalho que pede mais é recusado com `spindle_limit` (o interruptor de segurança `guard` é `reject` por omissão; com `warn` o trabalho passa com as rotações cortadas ao máximo do fuso e cada excesso listado em `spindle_warnings`).
* **Um armazém de projetos com versões:** um ficheiro nunca é sobrescrito, cada escrita é uma versão nova com o seu SHA-256, uma escrita sobre um ficheiro existente tem de dizer de que versão parte (`If-Match`), os bytes são verificados contra o seu hash em cada leitura e os nomes que poderiam sair da pasta ou que são do Windows são recusados.
* **Fabrico (desligado por omissão):** os ramos de fabrico de um ficheiro `.eh3d` do armazém (code, firmware, assembly, test, production, product), um pacote para a fábrica assinado no computador do dono, de modo que o servidor nunca tem a chave, e a importação dos lotes que voltam; um lote de outro projeto é sempre recusado, e os resultados sem uma assinatura verificada são recusados, salvo se um administrador pedir para os aceitar. Experimentado apenas nos testes. Ver [docs/FABRICATION.md](docs/FABRICATION.md).
* **Máquinas atrás de plugins:** as máquinas Bungard são o plugin `bungard` (as mesmas máquinas, os mesmos trabalhos, as mesmas rotas antigas) e um plugin `demo` sem hardware serve os testes, e os simuladores `laser` (limites de potência e de avanço, uma paragem de emergência que bloqueia), `pnp` (alimentadores e trabalhos de colocação) e `pcb` (verificações e relatórios) servem os programas de laser, de pick-and-place e de placas; `cnc` (um programa preso ao curso, um jog com limites, uma paragem de emergência que bloqueia até um administrador a libertar), `gerber` e `cam` (verificações Gerber, G-code para furar, contornos e isolamento) e `printer3d` (limites de temperatura por modelo, aquecedores vigiados, controladores para Moonraker e OctoPrint) fazem o mesmo para os programas de CNC, de ferramentas de placas e de impressão 3D; uma fila genérica guarda o histórico de cada trabalho e um fluxo de eventos (`GET /api/v1/events/stream`) deixa um cliente voltar a ligar-se com `Last-Event-ID` sem perder nada. Todos estes plugins são **só simulador**: as suas capacidades dizem `evidence: simulator` e o detalhe de cada uma das suas máquinas diz `simulator_only`, e nada correu num laser, numa fresadora, numa pick-and-place, numa estação de placas ou numa impressora reais através do servidor. O servidor pode anunciar-se na rede local (`_eh3d._tcp`, desligado por omissão), serve o seu próprio contrato em `GET /api/v1/openapi.json` e, atrás de um interruptor desligado por omissão e de uma chave por máquina, responde a rotas só de leitura para clientes do Moonraker e do OctoPrint. Também simulados: `vision` (os resultados dos programas de câmara como artefactos `vision-<kind>.json`) e `cad` (verificações e relatórios do ficheiro de projeto do PHOENIX-CAD), uma impressora Marlin numa linha série simulada e, como experiência, uma impressora Bambu Lab em modo LAN que nunca aceita um certificado que não seja o fixado; uma rota de quinta reparte uma impressão pelas impressoras livres e deixa cada cópia à espera de uma pessoa; atrás de mais dois interruptores, desligados por defeito, as rotas de compatibilidade também podem escrever (enviar para a fila, pausar, cancelar) e o servidor pode laminar uma malha em G-code dentro dos limites de um perfil de impressora. A rota de laminação também pode dar o programa como ficheiro G-code binário (`.bgcode`) e ler um, e lê ficheiros 3MF cujo modelo está comprimido com deflate; atrás do interruptor `bambu_lan_enabled`, desligado por defeito, o servidor pode chegar a uma impressora Bambu Lab real por TLS com o certificado fixado por impressão digital, uma experiência que só foi testada com uma impressora em memória. Na leitura de uma impressora sem impressão digital definida, o interruptor `bambu_remember_certificate` (desligado por defeito) guarda o certificado mostrado da primeira vez e depois só aceita esse, até um administrador o fazer esquecer. Com o interruptor `bambu_allow_files_read` (desligado por defeito), um operador pode ainda listar os ficheiros `.3mf` do armazenamento de uma destas impressoras e descarregá-los, só leitura: o servidor não consegue enviar, apagar, mudar o nome nem imprimir, e isto só foi experimentado contra uma impressora feita pelos testes. Os nós de alimentadores e de cabeça de uma máquina pick and place (EH3D-NODE-PNP-FEEDER e EH3D-NODE-PNP-HEAD) podem ser registados (`/api/v1/pnp/nodes`, desligado por defeito com `pnp_nodes_enabled`): o servidor pergunta-lhes com o seu token, mostra o seu estado na API e na frota, e trata o silêncio, um token recusado ou um nó que diz estar em estado seguro como não pronto, pelo que nenhum trabalho dessa máquina arranca entretanto (só simulador: os testes perguntam a nós em memória). Com `pnp_head_outputs_enabled`, desligado de origem, uma pessoa pode ainda usar o doseador de pasta e os atuadores genéricos de um nó de cabeça e mandar fazer a sua autoverificação: ligar alguma coisa exige o papel de operador, nunca o token de um programa nem um telemóvel, a palavra-passe escrita de novo a partir do Studio, um nó pronto e nenhum trabalho em curso na sua máquina; desligar e parar continuam abertos, e a paragem de todas as máquinas desliga essas saídas (experimentado só com uma cabeça em memória, nunca com uma real). Um trabalho de laser, de pick and place ou de CNC tem um hash que uma pessoa pode autorizar (`/api/v1/work/jobs/{id}/authorize`), e com `work_require_authorization` ligado só arranca com essa autorização. As ordens para uma impressora com Klipper ou OctoPrint podem ser desligadas (`printer3d_lan_enabled`, ligado por omissão): a impressora passa a ser lida, e só são enviadas a pausa, o cancelamento, o desligar dos aquecedores e a paragem de emergência.
* **Impressoras vigiadas, só leitura:** uma lista de impressoras 3D (Bambu Lab em modo LAN por TLS com certificado fixado, Klipper através do Moonraker, ou simuladas) cujo estado o servidor lê e mostra em `/api/v1/printers`: temperaturas, progresso, tempo restante, camadas, alertas e se há câmara. Nunca envia a uma impressora uma ordem, G-code ou um ficheiro, e nenhuma rota o poderia fazer. Desligado até `printers_enabled`; o código de acesso ou a chave de uma impressora é guardado à parte e mostrado como `***`. Experimentado apenas com impressoras em memória: nada correu contra uma impressora real. Cada impressora tem ainda o seu estado e os seus avisos em palavras simples nos oito idiomas (`GET /api/v1/printers/{id}/access`, com um som, um texto para voz e uma indicação de texto grande para os clientes usarem) e um historial de como as suas impressões começaram e acabaram (`GET /api/v1/printers/{id}/history`); as traduções não foram revistas por um falante nativo.
* **Um início de sessão para toda a aplicação:** o início de sessão diz para que aplicação é, cada pessoa vê e termina as suas sessões abertas e um administrador as de qualquer pessoa, as palavras-passe e o bloqueio seguem as definições, e a auditoria guarda os inícios de sessão, as recusas e os fechos, nunca um segredo; `GET /api/v1/auth/policy` mostra ao Studio os interruptores de segurança.
* **Mover à mão a partir do Studio:** um jog ou um disparo de teste a partir do Studio exigem escrever de novo a palavra-passe (verificada pelo servidor, expira após `motion_unlock_s` sem uso, 5 minutos por predefinição) e um botão mantido premido, como a partir de um telemóvel; largá-lo, ou perder a página ou a rede, para a máquina. Experimentado apenas nos simuladores. Ambos estão **desligados de origem**: primeiro um administrador ativa `hand_motion_enabled`.
* **Estado por MQTT, desligado por omissão:** com `mqtt_publish_enabled` o servidor publica o seu estado, a contagem dos trabalhos e o estado e avanço de cada máquina no seu broker MQTT. Só publica: não aceita ordens nem envia nomes ou segredos. Experimentado apenas contra um broker em memória ([docs/MQTT.md](docs/MQTT.md)).
* **Programas enviados do telemóvel para CNC e laser, desligado de fábrica:** uma lista curta do que o ficheiro pode conter e depois os limites da máquina; o trabalho fica sempre retido e só se arranca no Studio ou num painel, nunca no telemóvel. Apenas simulador.

## 🔒 Segurança e proteção

| Ameaça | Defesa |
|---|---|
| Qualquer pessoa na rede a enviar pedidos | cada pedido, exceto a verificação de saúde, a primeira configuração e o início de sessão, precisa de um token (`Authorization: Bearer`, ou `?ticket=` para o websocket); três papéis: o observador lê, o operador executa trabalhos, o administrador gere utilizadores, tokens e máquinas |
| Adivinhar uma palavra-passe | cinco palavras-passe erradas bloqueiam o nome, 30 s e depois 60 s, 120 s e assim por diante enquanto continuarem (`429 throttled`); a resposta não diz que parte estava errada, e um nome desconhecido custa tanto como um conhecido |
| Uma cópia da pasta de dados | as palavras-passe são hashes Argon2id; os tokens de sessão e de programa são aleatórios e só se guarda o seu SHA-256, por isso uma cópia da pasta não inicia sessão a ninguém; o token de um nó nunca é mostrado pela API |
| Tomar conta de um servidor novo | o primeiro administrador cria-se com um código de configuração que só a consola imprime |
| Deixar toda a gente de fora | o último administrador não pode ser apagado, desativado nem despromovido (`409 last_admin`) |
| Um trabalho que arranca sozinho ou um segundo trabalho numa máquina | um trabalho é criado pronto; só um operador o arranca, e uma máquina executa um trabalho de cada vez |
| Um plano que bateria na mesa ou usaria uma ferramenta em falta | o planeamento recusa com um código furos e trajetórias fora da mesa e ferramentas em falta ou fora de gama |
| O servidor morre enquanto a máquina se move | o nó pára sozinho quando a sua ligação se cala; o trabalho é marcado como falhado e nunca retoma sozinho; o serviço pára os seus trabalhos com SIGINT |
| Um pedido enorme | o corpo é limitado (`max_body_mb`, 8 MB por omissão) |
| Não saber quem fez o quê | uma linha de auditoria por cada início de sessão (também os falhados), trabalho, paragem e alteração, na consola e em `audit.jsonl`; um trabalho diz quem o iniciou e quem o parou; nenhum segredo é escrito |
| Um cliente que escreve o seu próprio endereço no cabeçalho do proxy | `X-Forwarded-For` só é acreditado com `trust_forwarded_for` ativado e só numa ligação a partir de 127.0.0.1; desativado por predefinição |
| Um token de programa esquecido num portátil emprestado | os tokens podem expirar (`days`, `token_default_days`) e a lista mostra quando cada um foi usado pela última vez |
| Um fio do servidor entra em pânico | com `exit_on_panic` (ativado) os trabalhos em curso são parados e o servidor sai para que o systemd o volte a iniciar |
| Um ficheiro de dados danificado | um erro, nunca um arranque silencioso do zero |
| Um serviço com direitos a mais | a unidade systemd corre com o seu próprio utilizador, com `NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp` e apenas três pastas graváveis (dados, atualizações e definições) |
| Um trabalho que pede ao fuso mais do que ele dá | com um fuso escolhido para a máquina, o planeamento recusa (`422 spindle_limit`) rotações ou avanços acima dos seus limites, tanto ao criar o trabalho como ao iniciá-lo; o interruptor é `reject` a menos que um administrador ponha `warn` |

**O que não é defendido:** o servidor não termina TLS, por isso tokens e palavras-passe atravessam a rede em claro a menos que se ponha HTTPS à frente; o token do websocket vai no endereço; não teve revisão independente. Comunique uma vulnerabilidade em privado (ver [SECURITY.md](SECURITY.md)).

## 🔌 Interfaces

| Interface | O que é | Onde |
|---|---|---|
| REST | `/api/v1/`: `health`, `setup`, `login`, `logout`, `session`, `account`, `users`, `tokens`, `updates`, `machines` (com `preview` e `jobs`), `jobs` (com `start`, `confirm`, `cancel`); JSON à entrada e à saída, erros como `{"error","detail"}` | [docs/API.md](docs/API.md), `src/api.rs` |
| Websocket | `GET /api/v1/events?ticket=...`: um `hello` com os resumos dos trabalhos, depois `job` e `job_removed` a cada alteração | [docs/API.md](docs/API.md) |
| Para a máquina | a `connection` de uma máquina é `node` (um EH3D-NODE-BUNGARD num endereço com o seu token) ou `demo` (o simulador) | [docs/API.md](docs/API.md), `src/machines.rs` |
| Linha de comandos | `eh3d-server [--config FICHEIRO] [--check]`; `--help` lista-a; `--check` verifica as definições e a pasta de dados sem arrancar (código de saída 1 se uma verificação falhar, 2 para uma linha de comandos incorreta) | `src/main.rs` |
| Serviço | um binário, porta 18200 por omissão, uma unidade systemd | [docs/DEPLOY.md](docs/DEPLOY.md), `deploy/eh3d-server.service` |
| Serviços comuns | `/api/v1/apps/{app}/projects`, `catalogs`, `plugins`, `work`, `notifications`, `auth`; `GET /api/v1/events/stream` envia eventos do servidor | [docs/SERVICES.md](docs/SERVICES.md), [docs/openapi.yaml](docs/openapi.yaml) |

## ⚙️ Configuração

`server.cfg` (ou o ficheiro dado com `--config`) tem 154 chaves opcionais; uma chave desconhecida ou um valor fora de gama é um erro ao arrancar. `server.cfg.example` explica-as.

| Chave | Por omissão | Gama | O que faz |
|---|---|---|---|
| `listen` | `127.0.0.1:18200` | um endereço e uma porta | onde o servidor escuta; por predefinição só este computador (18200 é a sua porta) |
| `network_open` | `false` | true ou false | escutar em todos os endereços do computador quando `listen` é só este computador; um interruptor da página de segurança, lido quando o servidor arranca |
| `update_allow_unsigned` | `false` | true ou false | deixar o auxiliar de atualizações instalar uma versão sem assinatura quando o seu hash está certo; um interruptor da página de segurança (desligado: exige-se assinatura) |
| `data_dir` | `data` | uma pasta | onde se guardam utilizadores, tokens, máquinas e trabalhos; faça cópia de segurança |
| `session_hours` | 12 | de 1 a 720 | quanto dura um início de sessão |
| `max_body_mb` | 8 | de 1 a 256 | o maior pedido, em megabytes |
| `keep_jobs` | 200 | de 10 a 100 000 | quantos trabalhos terminados a lista guarda |
| `exit_on_panic` | `true` | true ou false | quando um fio entra em pânico: para as máquinas e sai para que o serviço reinicie (false: só regista o pânico) |
| `backup_enabled` | `false` | true ou false | se um administrador pode fazer e repor cópias cifradas da pasta de dados |
| `tokens_manage_accounts` | `false` | true ou false | se um token de programa com permissões de administrador pode criar utilizadores e tokens, definir palavras-passe e subir funções |
| `trust_forwarded_for` | `false` | true ou false | toma o endereço do cliente de `X-Forwarded-For`, só numa ligação a partir de 127.0.0.1 (o proxy local) |
| `persist_sessions` | `false` | true ou false | guarda as sessões no disco (só o hash de cada token) para que um reinício não termine a sessão de ninguém |
| `token_default_days` | 0 | de 0 a 3650 | dias de validade de um token de programa quando não se indica nenhum (0: não expira) |
| `events_ping_s` | 30 | de 1 a 3600 | segundos entre os pings do websocket de eventos |
| `events_idle_s` | 90 | de 2 a 86400 | segundos sem qualquer sinal (um pong conta) antes de fechar esse websocket |
| `audit_file` | `true` | true ou false | escreve a auditoria (quem fez o quê) em `audit.jsonl` além da consola |
| `job_log` | `true` | true ou false | escreve uma linha no início e outra no fim de cada trabalho em `eh3d-jobs.log` |
| `log_max_kb` | 1024 | de 16 a 1048576 | quilobytes a partir dos quais a auditoria e o registo dos trabalhos são postos de parte (fica uma cópia anterior) |

Os limites e os interruptores dos serviços comuns (o armazém, os catálogos, a fila, o fluxo de eventos, os inícios de sessão, as palavras-passe) são chaves do mesmo ficheiro, cada uma explicada em `server.cfg.example`; `GET /api/v1/auth/policy` mostra a um administrador os interruptores de segurança.

Nomes de utilizadores e tokens: letras, dígitos, `.`, `_` e `-`, até 32 carateres; palavras-passe: de 8 a 128 carateres. Os valores afinados em cada máquina não estão aqui: vivem no registo da máquina, no formato do ficheiro de máquina dos programas.

## 🚀 Início rápido

Precisa de uma toolchain Rust estável, e do EH3D-DRILLPRO e do EH3D-ROUTEPRO junto a esta pasta (o servidor usa as suas bibliotecas).

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
python -I tools/ci_validate.py
```

Execute-o com `run.bat` (Windows) ou `./run.sh` (Linux); compila primeiro se for preciso. Enquanto não tem utilizadores, a consola mostra um código de configuração: crie o administrador com `POST /api/v1/setup`, inicie sessão, acrescente a máquina com o endereço e o token do seu nó e crie um token para cada programa. `server.cfg.example` lista as definições; `docs/DEPLOY.md` instala-o como serviço na CM5.

## 🧪 Testes

A suite tem 1902 testes (`cargo test`, executados em Windows e Linux na CI com o COMMON, DRILLPRO e o ROUTEPRO descarregados junto ao servidor): 946 nos módulos (definições e as suas gamas, utilizadores, papéis, tokens, o abrandamento perante palavras-passe erradas, os ficheiros e o livro de trabalhos, o planeamento), 55 sobre a interface de ponta a ponta através do router real (`tests/api.rs`), 2 que mantêm os exemplos de respostas lidos pelos clientes (`tests/examples.rs`) e 7 com os programas reais a enviar os seus trabalhos a um servidor real numa porta real, com a máquina no simulador (`tests/programs.rs`). Os restantes ficheiros de `tests/` somam mais 890 (os quatro serviços comuns com os seus documentos, artefactos, tarefas de cálculo, partilha, eventos, o catálogo de erros, as rotas do documento da API, uma paragem por sinal e um pânico). A CI executa também `cargo fmt --all --check`, `cargo clippy` com avisos como erros e `python -I tools/ci_validate.py`. Nada disto foi testado contra um nó ou uma máquina reais. O ajudante que faz as atualizações tem mais 74 testes próprios (`python -I tests/test_update_helper.py`, com o GitHub e o systemd substituídos por simulações). Mais dois ficheiros de testes verificam que um pânico que envenena um bloqueio não pára o servidor (`tests/poison.rs`) e que o binário real pára com SIGTERM (`tests/sigterm.rs`, em Linux); a cópia de segurança e os ficheiros da instalação têm 14 e 24 testes próprios (`tests/test_backup.py`, `tests/test_deploy_files.py`). Mais dois ficheiros de testes verificam o websocket de eventos num socket real (`tests/events.rs`, 3 testes) e o catálogo dos códigos de erro contra o código do servidor (`tests/errors.rs`, 3 testes). O contrato das rotas é verificado contra o router por `tests/openapi.rs` (6 testes) e por `python -I tools/check_openapi.py`, que a CI também executa.

## 🏗️ Compilação e publicação

A versão vive em `Cargo.toml` e em `eh3d.project.json`, e cada versão tem a sua entrada em [CHANGELOG.md](CHANGELOG.md). `build.sh` / `build.bat` compilam o binário de release (`target/release/eh3d-server`) com um painel em direto, e `test.sh` / `test.bat` executam só os testes; nenhum altera a versão. Ainda não foi publicada nenhuma versão. Numa CM5 (Linux aarch64) compila-se na própria máquina; `docs/DEPLOY.md` instala-o como serviço.

## 📂 Estrutura do repositório

<p align="center">
  <img src="images/repository-structure.svg" alt="Estrutura do repositório EH3D-SERVER" width="100%">
</p>

<details>
<summary>Versão em texto da árvore</summary>

```text
EH3D-SERVER/
├── src/
│   ├── api.rs                                                                                           as rotas REST e o websocket
│   ├── auth.rs                                                                                          utilizadores, papéis, tokens e abrandamento perante palavras-passe erradas
│   ├── plan.rs                                                                                          do pedido aos elementos que a máquina executa
│   ├── jobs.rs state.rs                                                                                 os trabalhos e aquilo de que o servidor é feito enquanto corre
│   ├── audit.rs errors.rs panic.rs                                                                      auditoria, registo, códigos de erro, saída em pânico
│   ├── machines.rs store.rs                                                                             as máquinas e os ficheiros escritos através de um temporário
│   ├── config.rs lib.rs main.rs                                                                         o ficheiro de definições, a raiz da biblioteca e o programa
│   ├── settings.rs                                                                                      o contrato das chaves de definições
│   ├── updates.rs  head.rs                                                                              as atualizações dos serviços
│   ├── inspect.rs                                                                                       a verificação de qualidade com a câmara da cabeça
│   ├── gcode.rs gcode_run.rs                                                                            G-code livre: limpeza, leitura e execução no simulador ou no GRBL
│   ├── spindle.rs                                                                                       o fuso de uma máquina, os seus limites e o interruptor de segurança
│   ├── pstore.rs api_pstore.rs                                                                          o armazém de projetos: versões, bloqueios, contentor
│   ├── api_fabrication.rs                                                                               fabrico: ramos, pacote de fábrica, lotes
│   ├── catalogs.rs api_catalogs.rs                                                                      os catálogos partilhados: materiais, ferramentas, bibliotecas
│   ├── plugins.rs work.rs feed.rs api_work.rs                                                           plugins de máquina, fila de trabalhos, eventos, avisos
│   ├── laser.rs pnp.rs pcb.rs plugin_*.rs                                                               as máquinas simuladas de laser, pick-and-place e placa
│   ├── printers.rs api_printers.rs printer_readers.rs printer_status.rs                                 as impressoras 3D vigiadas, só leitura
│   ├── printer_access.rs printer_history.rs                                                             as impressoras em palavras simples e o historial das impressões
│   ├── bambu_state.rs bambu_source.rs bambu_net.rs bambu_command.rs bambu_files.rs                      o estado de uma Bambu, só leitura
│   ├── pnp_nodes.rs api_pnp_nodes.rs                                                                    os nós das máquinas pick and place
│   ├── pnp_head.rs api_pnp_head.rs                                                                      o doseador, os atuadores e a verificação de uma cabeça, desligado de origem
│   ├── node_versions.rs                                                                                 as versões de firmware dos nós, só leitura
│   ├── node_update.rs api_node_update.rs                                                                a atualização do firmware dos nós de furação
│   ├── cnc.rs gerber.rs cam.rs                                                                          a máquina CNC simulada e os workers Gerber e CAM
│   ├── mdns.rs compat.rs                                                                                anúncio mDNS e chaves de compatibilidade
│   ├── printer3d.rs printer_drivers.rs simjobs.rs simclock.rs secrets.rs                                as impressoras 3D, os seus controladores e o que as simulações partilham
│   ├── marlin.rs bambu.rs bambu_mqtt.rs tls_pin.rs printer_lan.rs slicer.rs api_slice.rs multipart.rs   as impressoras Marlin e Bambu Lab (simuladas) e o pequeno laminador
│   ├── bgcode.rs inflate.rs heatshrink.rs                                                               ficheiros G-code binários (.bgcode) e a compressão que usam
│   ├── apps.rs api_auth.rs                                                                              as aplicações e o início de sessão único para todas
│   └── backup.rs health.rs api_system.rs                                                                o estado do sistema, o pacote de suporte e a cópia cifrada
├── tests/                                                                                               a interface de ponta a ponta no simulador e os programas reais contra um servidor real
├── docs/                                                                                                a API, o seu contrato OpenAPI, o guia para executar o servidor e os dados das duas imagens
├── deploy/                                                                                              as unidades systemd e os ajudantes do serviço
├── server.cfg.example                                                                                   o ficheiro de definições com cada chave explicada
├── tools/                                                                                               verificações de CI e README, OpenAPI, o painel dos scripts e ferramentas de imagens
├── images/                                                                                              banner e as imagens de Arquitetura e Estrutura do repositório
├── .github/                                                                                             fluxos de CI e de publicação, modelos de issues e pull requests
├── build.sh build.bat                                                                                   compila o binário de release com um painel em direto
├── run.sh run.bat                                                                                       arranca o servidor (compila antes se for preciso)
├── eh3d.project.json                                                                                    manifesto: versão, papel, maturidade e comando de compilação
├── Cargo.toml Cargo.lock                                                                                o pacote Rust, as suas dependências e as bibliotecas dos dois programas
├── rust-toolchain.toml                                                                                  a toolchain de Rust fixada
├── CHANGELOG.md                                                                                         o que mudou em cada versão
├── SECURITY.md SUPPORT.md                                                                               como comunicar uma vulnerabilidade e onde perguntar
└── CONTRIBUTING.md CODE_OF_CONDUCT.md LICENSE                                                           como contribuir, o código de conduta e a licença
```

</details>

## 🗺️ Roteiro e limites conhecidos

**Limites conhecidos hoje**

* Nada correu numa máquina real através do servidor: os trabalhos só correram contra o simulador e a ligação ao EH3D-NODE-BUNGARD não foi alcançada a sério.
* O servidor não termina TLS; ponha HTTPS à frente antes que algo de fora lhe chegue. Não teve revisão independente.
* Dos clientes além dos programas, o EH3D-STUDIO e a app Android existem; a app iOS e os painéis táteis estão em desenvolvimento. Nenhum foi experimentado com uma máquina real.
* Precisa das pastas do EH3D-DRILLPRO e do EH3D-ROUTEPRO ao lado, porque usa as suas bibliotecas.
* Um trabalho que corria quando o servidor parou é marcado como falhado e não retoma.
* Nenhuma aplicação usa ainda os serviços comuns (armazém de projetos, catálogos, fila genérica, início de sessão único): estão descritos e testados num computador, não experimentados com um cliente real nem com uma máquina real.

**A seguir**

* Executar um trabalho completo numa máquina real através do servidor e do nó.
* HTTPS no próprio servidor.
* Usar os LED do nó e o seu buffer para terminar um trabalho retido quando o servidor desaparece.
* Construir o primeiro cliente além dos programas.

## 🌍 Idiomas

O README e os textos existem em inglês, espanhol, francês, italiano, alemão, chinês, japonês e português europeu.

## 🔗 Projetos relacionados

* [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO): o programa de furação; a sua biblioteca planeia e executa os trabalhos de furação
* [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO): o programa de fresagem; a sua biblioteca planeia os trabalhos de fresagem
* [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD): o nó na caixa da máquina com que o servidor fala
* [EH3D-COMMON](https://github.com/JuanenRac/EH3D-COMMON): as partes comuns da família

## 📚 Documentação

* [A API](docs/API.md): cada pedido, o trabalho e a vista que um cliente desenha, os estados e o websocket.
* [As rotas](docs/openapi.yaml): o contrato OpenAPI de cada rota (papel, âmbito, esquemas, exemplos e códigos de erro), com a sua tabela em [docs/ROUTES.md](docs/ROUTES.md).
* [O contrato de definições](docs/CLIENT_SYNC.md): cada chave de `server.cfg` com o seu intervalo, valor por omissão, forma de a alterar e textos em oito idiomas (`docs/settings-contract.json`, servido por `GET /api/v1/settings/contract`), e como o Studio e as apps se mantêm em dia. `GET /api/v1/settings/values` é a sua vista leve, só de leitura, para qualquer início de sessão (alguns KB, com `ETag`, sem segredos, textos nem caminhos), para os ecrãs das máquinas.
* [Os serviços comuns](docs/SERVICES.md): o armazém de projetos, os catálogos partilhados, os plugins de máquina com a fila e os eventos e o início de sessão único, cada um com a sua página ([PROJECT_STORE.md](docs/PROJECT_STORE.md), [CATALOGS.md](docs/CATALOGS.md), [MACHINE_PLUGINS.md](docs/MACHINE_PLUGINS.md), [AUTH.md](docs/AUTH.md)).
* [A execução do projeto, a auditoria e os interruptores de segurança](docs/DESIGN_RUN.md): executar o programa de projeto instalado sobre uma placa de um projeto, com o relatório guardado como ficheiro do projeto, e o que o administrador lê e altera com o servidor em funcionamento ([AUTH.md](docs/AUTH.md)).
* [Executar o servidor](docs/DEPLOY.md): a compilação, o primeiro arranque, o serviço na CM5 e a segurança da instalação.
* [Registo de alterações](CHANGELOG.md)

## 🤝 Contribuir e comunidade

* Antes de um pull request execute `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` e `python -I tools/ci_validate.py`: tudo tem de passar. Consulte [CONTRIBUTING.md](CONTRIBUTING.md) e o [código de conduta](CODE_OF_CONDUCT.md).
* O README existe em oito idiomas: uma alteração ao texto faz-se nos oito ficheiros, e as duas imagens são desenhadas a partir de `docs/architecture.json` e `docs/structure.json` com `tools/make_architecture.py` e `tools/make_structure.py`.
* Uma alteração a uma rota da API precisa da sua entrada em `docs/API.md`, de um teste através do router real e, para um pedido que altera algo, do papel que o pode fazer. Precisa também da sua operação no documento OpenAPI: executa `python tools/make_openapi.py`, que escreve `docs/openapi.yaml`, `docs/openapi.json` e `docs/ROUTES.md`.
* Comunique uma vulnerabilidade em privado: [SECURITY.md](SECURITY.md). Perguntas, ideias e relatórios: electrohobby3d@gmail.com ([SUPPORT.md](SUPPORT.md)).

## 👤 AUTOR

**JuanenRac (Electro Hobby 3D)** · electrohobby3d@gmail.com

## 📜 LICENÇA

Software: GPL-3.0-or-later. Ver [LICENSE](LICENSE). Os projetos de hardware da suite usam a CERN OHL-S.
