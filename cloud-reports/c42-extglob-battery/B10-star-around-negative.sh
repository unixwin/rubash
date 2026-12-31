shopt -s extglob
for v in z az aaz aaaz baz a
do
    case $v in
        *(a|!(aa))z) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
