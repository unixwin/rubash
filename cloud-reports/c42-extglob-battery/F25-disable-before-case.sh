shopt -s extglob
shopt -u extglob
case leaf in @(leaf|stem)) printf yes ;; esac
