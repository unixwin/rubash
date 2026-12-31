shopt -s extglob
case drum in
    @(bell|$(printf drum))) printf hit ;;
    *) printf miss ;;
esac
