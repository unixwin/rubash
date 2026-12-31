shopt -s extglob
p=('unused' '+(i)@(v|x)')
for v in ix iix iv v ''
do
    case $v in
        ${p[1]}) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
