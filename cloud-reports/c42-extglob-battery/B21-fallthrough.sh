shopt -s extglob
case cobalt in
    !(crimson|teal)) printf a ;&
    +(na)) printf b ;;&
    co@(balt|il)) printf c ;;
esac
