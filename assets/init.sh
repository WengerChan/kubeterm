# KubeTerm v5.0 BusyBox ash 初始化脚本（通过 ENV 环境变量加载）

# 命令历史记录
export HISTFILE="${HOME:-$USERPROFILE}/.kubeterm_history"
export HISTSIZE=5000

# v5.0 极简提示符（<当前目录> -> ，默认 ~ -> ）
export PS1='\w -> '

# K8s 常用别名
alias k='kubectl'
alias kgp='kubectl get pods'
alias kgs='kubectl get svc'
alias kgn='kubectl get nodes'
alias kga='kubectl get pods -A'
alias kdp='kubectl describe pod'
alias kl='kubectl logs -f'
alias ke='kubectl exec -it'
alias ll='ls -la'
