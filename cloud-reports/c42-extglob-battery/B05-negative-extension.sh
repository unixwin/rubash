shopt -s extglob
for v in x.tmp y.bak z a.tmp2 .tmp ''
do
    case $v in
        !(*.bak|*.tmp)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
