shopt -s extglob
for v in log log.old .old x.old ''
do
    case $v in
        !(log)?(.old)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
