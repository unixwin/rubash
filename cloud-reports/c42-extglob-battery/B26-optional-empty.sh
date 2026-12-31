shopt -s extglob
for v in '' a '?()'
do
    case $v in
        ?()) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
