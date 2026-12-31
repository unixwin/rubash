shopt -s extglob
for v in a b 'a|b' c ''
do
    case $v in
        @("a|b"|c)) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
