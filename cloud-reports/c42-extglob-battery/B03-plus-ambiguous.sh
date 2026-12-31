shopt -s extglob
for v in 0 10 100 10100 101 1000
do
    case $v in
        +(1|10)0) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
