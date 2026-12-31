shopt -s extglob
for v in xs xrs xrrs xrr
do
    case $v in
        x+(?(r))s) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
