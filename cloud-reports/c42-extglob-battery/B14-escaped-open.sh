shopt -s extglob
for v in 'x(y' w xy x
do
    case $v in
        @(x\(y|w)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
