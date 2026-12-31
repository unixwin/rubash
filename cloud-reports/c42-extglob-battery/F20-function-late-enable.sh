shopt -u extglob
pick() {
    shopt -s extglob
    case $1 in +(pep)) printf hit ;; esac
}
pick pep
