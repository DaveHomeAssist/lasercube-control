# PSScriptAnalyzer settings for every tools/**/*.ps1 (T74).
# Nick's PC runs Windows PowerShell 5.1, so these rules flag syntax, commands
# and .NET types that 5.1 on Windows 10/11 does not have.
@{
    IncludeRules = @(
        'PSUseCompatibleSyntax',
        'PSUseCompatibleCommands',
        'PSUseCompatibleTypes',
        'PSAvoidUsingCmdletAliases',
        'PSAvoidAssignmentToAutomaticVariable',
        'PSPossibleIncorrectComparisonWithNull',
        'PSUseBOMForUnicodeEncodedFile',
        'PSAvoidUsingPlainTextForPassword',
        'PSAvoidUsingConvertToSecureStringWithPlainText'
    )
    Rules = @{
        PSUseCompatibleSyntax = @{
            Enable         = $true
            TargetVersions = @('5.1')
        }
        PSUseCompatibleCommands = @{
            Enable         = $true
            # Windows PowerShell 5.1 on Windows 10 1809 / Server 2019 (bundled profile).
            TargetProfiles = @('win-48_x64_10.0.17763.0_5.1.17763.316_x64_4.0.30319.42000_framework')
        }
        PSUseCompatibleTypes = @{
            Enable         = $true
            TargetProfiles = @('win-48_x64_10.0.17763.0_5.1.17763.316_x64_4.0.30319.42000_framework')
            # Loaded by the scripts themselves with Add-Type (System.Windows.Forms,
            # System.Runtime.WindowsRuntime), so they exist at run time on 5.1.
            IgnoreTypes    = @(
                'System.Windows.Forms.Application', 'System.Windows.Forms.Button',
                'System.Windows.Forms.ColumnStyle', 'System.Windows.Forms.Form',
                'System.Windows.Forms.Keys', 'System.Windows.Forms.Label',
                'System.Windows.Forms.MessageBox', 'System.Windows.Forms.Padding',
                'System.Windows.Forms.RowStyle', 'System.Windows.Forms.SizeType',
                'System.Windows.Forms.TableLayoutPanel', 'System.WindowsRuntimeSystemExtensions'
            )
        }
    }
}
