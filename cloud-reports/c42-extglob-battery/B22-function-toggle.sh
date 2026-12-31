shopt -s extglob
pick() {
    case $1 in
        ?(re)@(cast|form)) printf yes ;;
        *) printf no ;;
    esac
}
pick recast
shopt -u extglob
pick recast
