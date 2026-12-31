shopt -s extglob
for v in 'a)' b a 'b)'
do
    case $v in
        @("a)"|b)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
