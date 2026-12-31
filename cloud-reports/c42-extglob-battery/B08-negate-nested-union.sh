shopt -s extglob
for v in wet-7 dry-01 wet-x dry -1 ''
do
    case $v in
        !(@(wet|dry)-+([0-9]))) printf Y ;;
        *) printf n ;;
    esac
done
printf '\n'
