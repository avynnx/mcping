
using namespace System.Management.Automation
using namespace System.Management.Automation.Language

Register-ArgumentCompleter -Native -CommandName 'mcping' -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)

    $commandElements = $commandAst.CommandElements
    $command = @(
        'mcping'
        for ($i = 1; $i -lt $commandElements.Count; $i++) {
            $element = $commandElements[$i]
            if ($element -isnot [StringConstantExpressionAst] -or
                $element.StringConstantType -ne [StringConstantType]::BareWord -or
                $element.Value.StartsWith('-') -or
                $element.Value -eq $wordToComplete) {
                break
        }
        $element.Value
    }) -join ';'

    $completions = @(switch ($command) {
        'mcping' {
            [CompletionResult]::new('-t', '-t', [CompletionResultType]::ParameterName, 'Per-server timeout')
            [CompletionResult]::new('--timeout', '--timeout', [CompletionResultType]::ParameterName, 'Per-server timeout')
            [CompletionResult]::new('-s', '-s', [CompletionResultType]::ParameterName, 'Icon size in pixels')
            [CompletionResult]::new('--icon-size', '--icon-size', [CompletionResultType]::ParameterName, 'Icon size in pixels')
            [CompletionResult]::new('-b', '-b', [CompletionResultType]::ParameterName, 'Ping Bedrock servers instead of Java')
            [CompletionResult]::new('--bedrock', '--bedrock', [CompletionResultType]::ParameterName, 'Ping Bedrock servers instead of Java')
            [CompletionResult]::new('-a', '-a', [CompletionResultType]::ParameterName, 'Ping both Java and Bedrock')
            [CompletionResult]::new('--all', '--all', [CompletionResultType]::ParameterName, 'Ping both Java and Bedrock')
            [CompletionResult]::new('-j', '-j', [CompletionResultType]::ParameterName, 'Print JSON instead')
            [CompletionResult]::new('--json', '--json', [CompletionResultType]::ParameterName, 'Print JSON instead')
            [CompletionResult]::new('-n', '-n', [CompletionResultType]::ParameterName, 'Don''t draw the server icon')
            [CompletionResult]::new('--no-icon', '--no-icon', [CompletionResultType]::ParameterName, 'Don''t draw the server icon')
            [CompletionResult]::new('-v', '-v', [CompletionResultType]::ParameterName, 'Show each step of the ping')
            [CompletionResult]::new('--verbose', '--verbose', [CompletionResultType]::ParameterName, 'Show each step of the ping')
            [CompletionResult]::new('-u', '-u', [CompletionResultType]::ParameterName, 'Uninstall mcping')
            [CompletionResult]::new('--uninstall', '--uninstall', [CompletionResultType]::ParameterName, 'Uninstall mcping')
            [CompletionResult]::new('-h', '-h', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('--help', '--help', [CompletionResultType]::ParameterName, 'Print help')
            [CompletionResult]::new('-V', '-V ', [CompletionResultType]::ParameterName, 'Print version')
            [CompletionResult]::new('--version', '--version', [CompletionResultType]::ParameterName, 'Print version')
            break
        }
    })

    $completions.Where{ $_.CompletionText -like "$wordToComplete*" } |
        Sort-Object -Property ListItemText
}
