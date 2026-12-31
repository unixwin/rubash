shopt -s extglob
case whistle in
    @(wind|whistle)) printf A ;;&
    wh+(i|s)tle) printf B ;;&
    !(wh*)) printf C ;;
    *) printf D ;;
esac
